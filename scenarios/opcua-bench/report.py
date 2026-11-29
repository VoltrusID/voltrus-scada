#!/usr/bin/env python3
"""bench.py results (JSON lines) to the tables and charts of docs/benchmarks/opcua-ingest.md.

    report.py results.jsonl [--env env.txt] [--charts DIR]

One row per client and cell: the median of the runs that completed, with the run count; runs that ended early
are counted and named. "instr/change" is instructions per second / changes per second made by the simulator
among the monitored tags, the figure to compare (it hardly moves with load). Writes Markdown to stdout and, with
--charts, cpu-10k.svg and rss-10k.svg to DIR.
"""
import argparse
import json
import os
import statistics
from collections import defaultdict

NAMES = {
    'voltrus-musl': 'Voltrus, musl (as shipped)',
    'voltrus-musl-64M': 'Voltrus, musl, MemoryMax=64M',
    'voltrus-musl-before': 'Voltrus main before this branch, musl',
    'voltrus-musl-before-64M': 'Voltrus main before this branch, musl, MemoryMax=64M',
    'voltrus': 'Voltrus, glibc',
    'voltrus-nohist': 'Voltrus, glibc, historian/alarm cycle off',
    'asyncua': 'Python asyncua',
    'node-opcua': 'node-opcua',
    'telegraf': 'Telegraf (file output)',
    'telegraf-discard': 'Telegraf (discard output)',
}
ORDER = list(NAMES)
CELLS = [(1000, 1000, 10), (10000, 1000, 10), (50000, 1000, 10), (10000, 100, 100)]
METRICS = ['delivered_pct', 'sim_ticks_pct', 'instr_per_change', 'cpu_pct_task_clock', 'rss_mib', 'rss_anon_mib', 'rss_peak_mib',
           'latency_p50_ms', 'latency_p99_ms', 'allocs_per_value']


def load(paths):
    groups = defaultdict(list)
    for path in paths:
        for line in open(path):
            if not line.strip():
                continue
            r = json.loads(line)
            if r.get('instructions_per_s') and r.get('produced_per_s'):
                r['instr_per_change'] = r['instructions_per_s'] / r['produced_per_s']
            key = (r.get('label') or r.get('client'), r['tags'], r['rate_ms'], int(r['change_pct']))
            groups[key].append(r)
    return groups


def summary(runs):
    ok = [r for r in runs if not r.get('error') and r.get('instr_per_change')]
    out = {'n': len(ok), 'runs': len(runs), 'errors': sorted({r['error'] for r in runs if r.get('error')})}
    for m in METRICS:
        xs = [r[m] for r in ok if r.get(m) is not None]
        out[m] = statistics.median(xs) if xs else None
        out[m + '_range'] = (min(xs), max(xs)) if xs else None
    return out


def num(v, digits=0):
    if v is None:
        return '–'
    if digits == 0:
        return f'{round(v):,}'
    return f'{v:,.{digits}f}'


def short_error(errors):
    if any('memory limit' in e for e in errors):
        return 'killed at the memory limit'
    return '; '.join(e[:60] for e in errors) or 'failed'


def row(name, s):
    if not s['n']:
        return f"| {name} | {short_error(s['errors'])} ({s['runs'] - s['n']}/{s['runs']} runs) |" + ' |' * 10
    lo, hi = s['instr_per_change_range']
    note = '' if s['n'] == s['runs'] else f" ({s['runs'] - s['n']} of {s['runs']} runs: {short_error(s['errors'])})"
    return (f"| {name}{note} | {num(s['delivered_pct'], 1)} | {num(s['sim_ticks_pct'], 1)} "
            f"| {num(s['instr_per_change'])} "
            f"| {num(lo)}–{num(hi)} | {num(s['cpu_pct_task_clock'], 1)} | {num(s['rss_mib'])} "
            f"| {num(s['rss_anon_mib'])} | {num(s['rss_peak_mib'])} | {num(s['latency_p50_ms'])} | {num(s['latency_p99_ms'])} "
            f"| {s['n']} |")


HEADER = ('| Client | delivered % | sim ticks % | instr/change (median) | instr/change (min–max) | CPU % of one core '
          '| RSS MiB, end of window | of which anonymous | peak RSS MiB | latency p50 ms | latency p99 ms | runs |\n'
          '|---|---|---|---|---|---|---|---|---|---|---|---|')


def tables(groups):
    out = []
    for tags, rate, pct in CELLS:
        present = [c for c in ORDER if (c, tags, rate, pct) in groups]
        if not present:
            continue
        out.append(f'\n### {tags:,} tags, {rate:,} ms, {pct} % change per tick\n')
        out.append(HEADER)
        for c in present:
            out.append(row(NAMES[c], summary(groups[(c, tags, rate, pct)])))
    allocs = [(c, cell, summary(groups[(c, *cell)])) for c in ('voltrus',) for cell in CELLS
              if (c, *cell) in groups]
    if allocs:
        out.append('\n### Allocations per value delivered (Voltrus glibc build, counting allocator)\n')
        out.append('| Cell | allocs/value |\n|---|---|')
        for _, (tags, rate, pct), s in allocs:
            out.append(f"| {tags:,} tags, {rate:,} ms, {pct} % | {num(s['allocs_per_value'], 2)} |")
    return '\n'.join(out)


# ── Charts: horizontal bars, one series, value labelled on every bar ──

INK, MUTED, GRID, SURFACE, BAR = '#0b0b0b', '#52514e', '#e4e3df', '#fcfcfb', '#2a78d6'


def esc(t):
    return str(t).replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;')


def hbar_panels(title, panels, unit, path, cap=None):
    """panels: [(subtitle, [(label, value or None, note)])]; one shared x scale so the panels compare."""
    label_w, bar_w, row_h, gap = 300, 360, 26, 30
    vmax = max([v for _, rows in panels for _, v, _ in rows if v is not None] + [cap or 0]) * 1.15
    height = 48 + sum(28 + row_h * len(rows) + gap for _, rows in panels)
    width = label_w + bar_w + 90
    svg = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
           f'viewBox="0 0 {width} {height}" font-family="system-ui, -apple-system, Segoe UI, sans-serif" '
           f'font-size="13" role="img" aria-label="{esc(title)}">',
           f'<rect width="100%" height="100%" fill="{SURFACE}"/>',
           f'<text x="16" y="26" font-size="15" font-weight="600" fill="{INK}">{esc(title)}</text>']
    y = 48
    for sub, rows in panels:
        svg.append(f'<text x="16" y="{y + 16}" font-weight="600" fill="{MUTED}">{esc(sub)}</text>')
        y += 28
        if cap:
            cx = label_w + bar_w * cap / vmax
            svg.append(f'<line x1="{cx:.1f}" y1="{y - 4}" x2="{cx:.1f}" y2="{y + row_h * len(rows)}" '
                       f'stroke="{MUTED}" stroke-dasharray="3 3"/>')
            svg.append(f'<text x="{cx + 4:.1f}" y="{y + 6}" font-size="11" fill="{MUTED}">{esc(cap_label)}</text>'
                       if (cap_label := f'{cap:g} {unit}') else '')
        for label, v, note in rows:
            svg.append(f'<text x="{label_w - 10}" y="{y + 17}" text-anchor="end" fill="{INK}">{esc(label)}</text>')
            svg.append(f'<line x1="{label_w}" y1="{y + 2}" x2="{label_w}" y2="{y + row_h - 2}" stroke="{GRID}"/>')
            if v is None:
                svg.append(f'<text x="{label_w + 6}" y="{y + 17}" fill="{MUTED}">{esc(note or "no result")}</text>')
            else:
                w = max(2.0, bar_w * v / vmax)
                svg.append(f'<rect x="{label_w}" y="{y + 5}" width="{w:.1f}" height="{row_h - 10}" rx="4" '
                           f'fill="{BAR}"><title>{esc(label)}: {v:,.1f} {unit}</title></rect>')
                svg.append(f'<text x="{label_w + w + 6:.1f}" y="{y + 17}" fill="{INK}">'
                           f'{v:,.1f} {esc(unit)}{esc(" " + note if note else "")}</text>')
            y += row_h
        y += gap
    svg.append('</svg>')
    with open(path, 'w') as f:
        f.write('\n'.join(svg) + '\n')


def charts(groups, out_dir):
    def rows(cell, metric, note_delivered=False, extra=False):
        out = []
        for c in ORDER:
            if (c, *cell) not in groups or (not extra and ('before' in c or '64M' in c)):
                continue
            s = summary(groups[(c, *cell)])
            v = s[metric] if s['n'] else None
            note = None
            if not s['n']:
                note = short_error(s['errors'])
            elif note_delivered and s['delivered_pct'] is not None and s['delivered_pct'] < 98:
                note = f"({s['delivered_pct']:.0f} % delivered)"
            out.append((NAMES[c], v, note))
        return out

    hbar_panels('CPU time of the ingest process, % of one core (laptop, 1-core cap; median)',
                [('10,000 tags, 1 s, 10 % change (1,000 changes/s)', rows((10000, 1000, 10), 'cpu_pct_task_clock')),
                 ('10,000 tags, 100 ms, 100 % change (100,000 changes/s)',
                  rows((10000, 100, 100), 'cpu_pct_task_clock', True))],
                '%', os.path.join(out_dir, 'cpu-10k.svg'), cap=100)
    hbar_panels('Resident memory of the ingest process, MiB (10,000 tags, 1 s, 10 %; median)',
                [('End of the measured window', rows((10000, 1000, 10), 'rss_mib', extra=True)),
                 ('Peak (VmHWM, whole run)', rows((10000, 1000, 10), 'rss_peak_mib', extra=True))],
                'MiB', os.path.join(out_dir, 'rss-10k.svg'), cap=64)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('results', nargs='+')
    ap.add_argument('--env')
    ap.add_argument('--charts')
    a = ap.parse_args()
    groups = load(a.results)
    if a.env:
        print('```\n' + open(a.env).read().rstrip() + '\n```')
    print(tables(groups))
    if a.charts:
        os.makedirs(a.charts, exist_ok=True)
        charts(groups, a.charts)


if __name__ == '__main__':
    main()
