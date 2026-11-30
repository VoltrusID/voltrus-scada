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


def mib(limit):
    """'512M' -> 512.0 (MiB), None when not set."""
    if not limit:
        return None
    n, unit = float(limit[:-1]), limit[-1].upper()
    return n * {'K': 1 / 1024, 'M': 1, 'G': 1024}.get(unit, 1)


def classify(r):
    """A run that completed but delivered nothing counts as failed: a client stuck at its memory limit spends
    the window in the kernel's reclaim (task clock runs, user-space instructions do not)."""
    if r.get('error') or r.get('delivered_pct') is None or r['delivered_pct'] >= 1:
        return r
    limit = mib(r.get('memory_max'))
    near = limit and (r.get('rss_anon_mib') or 0) > 0.9 * limit
    return {**r, 'error': 'stalled at the memory limit (nothing delivered in the window)' if near
            else 'nothing delivered in the window'}


def summary(runs):
    runs = [classify(r) for r in runs]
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
        kinds = {'killed' if 'killed' in e else 'stalled' for e in errors if 'memory limit' in e}
        return ' or '.join(sorted(kinds)) + ' at the memory limit'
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

INK, MUTED, GRID, SURFACE, BAR, LIGHT = '#0b0b0b', '#52514e', '#e4e3df', '#fcfcfb', '#2a78d6', '#a9c6ec'


def esc(t):
    return str(t).replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;')


def hbar_panels(title, panels, unit, path, cap=None, legend=None):
    """panels: [(subtitle, [(label, value, note)])]; value is a number, None (note says why), or (part, total) for
    a bar whose first `part` is drawn solid and the rest light (`legend` names the two). One x scale for all."""
    label_w, bar_w, row_h, gap = 300, 380, 26, 30
    total = lambda v: v[1] if isinstance(v, tuple) else v
    vmax = max([total(v) for _, rows in panels for _, v, _ in rows if v is not None] + [cap or 0]) * 1.12
    top = 48 + (22 if legend else 0)
    height = top + sum(40 + row_h * len(rows) + gap for _, rows in panels)
    width = label_w + bar_w + 200
    svg = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
           f'viewBox="0 0 {width} {height}" font-family="system-ui, -apple-system, Segoe UI, sans-serif" '
           f'font-size="13" role="img" aria-label="{esc(title)}">',
           f'<rect width="100%" height="100%" fill="{SURFACE}"/>',
           f'<text x="16" y="26" font-size="15" font-weight="600" fill="{INK}">{esc(title)}</text>']
    if legend:
        svg.append(f'<rect x="16" y="40" width="12" height="12" rx="2" fill="{BAR}"/>'
                   f'<text x="34" y="50" fill="{MUTED}">{esc(legend[0])}</text>'
                   f'<rect x="{34 + 8 * len(legend[0]) + 16}" y="40" width="12" height="12" rx="2" fill="{LIGHT}"/>'
                   f'<text x="{34 + 8 * len(legend[0]) + 34}" y="50" fill="{MUTED}">{esc(legend[1])}</text>')
    y = top
    for sub, rows in panels:
        svg.append(f'<text x="16" y="{y + 16}" font-weight="600" fill="{MUTED}">{esc(sub)}</text>')
        y += 40
        if cap:
            cx = label_w + bar_w * cap / vmax
            svg.append(f'<line x1="{cx:.1f}" y1="{y - 6}" x2="{cx:.1f}" y2="{y + row_h * len(rows)}" '
                       f'stroke="{MUTED}" stroke-dasharray="3 3"/>')
            svg.append(f'<text x="{cx:.1f}" y="{y - 10}" text-anchor="middle" font-size="11" fill="{MUTED}">'
                       f'{cap:g} {esc(unit)}</text>')
        for label, v, note in rows:
            svg.append(f'<text x="{label_w - 10}" y="{y + 17}" text-anchor="end" fill="{INK}">{esc(label)}</text>')
            svg.append(f'<line x1="{label_w}" y1="{y + 2}" x2="{label_w}" y2="{y + row_h - 2}" stroke="{GRID}"/>')
            if v is None:
                svg.append(f'<text x="{label_w + 6}" y="{y + 17}" fill="{MUTED}">{esc(note or "no result")}</text>')
                y += row_h
                continue
            part, whole = v if isinstance(v, tuple) else (v, v)
            w = max(2.0, bar_w * whole / vmax)
            tip = f'{label}: {whole:,.1f} {unit}' + (f' ({part:,.1f} {legend[0]})' if isinstance(v, tuple) else '')
            if isinstance(v, tuple):
                wp = max(2.0, bar_w * part / vmax)
                svg.append(f'<rect x="{label_w}" y="{y + 5}" width="{w:.1f}" height="{row_h - 10}" rx="4" '
                           f'fill="{LIGHT}"><title>{esc(tip)}</title></rect>')
                svg.append(f'<rect x="{label_w}" y="{y + 5}" width="{wp:.1f}" height="{row_h - 10}" rx="4" '
                           f'fill="{BAR}" stroke="{SURFACE}" stroke-width="1"><title>{esc(tip)}</title></rect>')
                text = f'{whole:,.0f} {unit} ({part:,.0f} {legend[0]})'
            else:
                # In a chart with a legend, a plain total is neither of the two parts: gray.
                fill = '#7d7c78' if legend else BAR
                svg.append(f'<rect x="{label_w}" y="{y + 5}" width="{w:.1f}" height="{row_h - 10}" rx="4" '
                           f'fill="{fill}"><title>{esc(tip)}</title></rect>')
                text = f'{whole:,.1f} {unit}'
            svg.append(f'<text x="{label_w + w + 6:.1f}" y="{y + 17}" fill="{INK}">'
                       f'{esc(text)}{esc(" " + note if note else "")}</text>')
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
            if v is not None and metric == 'rss_mib' and s['rss_anon_mib'] is not None:
                v = (s['rss_anon_mib'], v)
            note = None
            if not s['n']:
                note = short_error(s['errors'])
            elif note_delivered and s['delivered_pct'] is not None and s['delivered_pct'] < 98:
                note = f"({s['delivered_pct']:.0f} % delivered)"
            out.append((NAMES[c], v, note))
        return out

    hbar_panels('CPU time of the ingest process, % of one core (laptop, 1-core limit; median)',
                [('10,000 tags, 1 s, 10 % change (1,000 changes/s)', rows((10000, 1000, 10), 'cpu_pct_task_clock')),
                 ('10,000 tags, 100 ms, 100 % change (100,000 changes/s)',
                  rows((10000, 100, 100), 'cpu_pct_task_clock', True))],
                '%', os.path.join(out_dir, 'cpu-10k.svg'), cap=100)
    hbar_panels('Resident memory of the ingest process, MiB (10,000 tags, 1 s, 10 %; laptop; median)',
                [('End of the measured window: anonymous + file-backed', rows((10000, 1000, 10), 'rss_mib', extra=True)),
                 ('Peak RSS (VmHWM, whole run, including start-up and project import), total',
                  rows((10000, 1000, 10), 'rss_peak_mib', extra=True))],
                'MiB', os.path.join(out_dir, 'rss-10k.svg'), cap=64, legend=('anonymous', 'file-backed (executable)'))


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
