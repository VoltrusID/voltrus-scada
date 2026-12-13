#!/usr/bin/env python3
"""Generate templates/liquid-food/project.yaml.

An original Voltrus industry template: a generic liquid-food (dairy or
beverage) plant in three parts.

* Process: raw receiving and three silos, a recipe mixing tank with
  ingredient dosing, an HTST pasteuriser (regeneration, heating, holding
  tube, flow-diversion valve, cooling, homogeniser), buffer tanks and a filler.
* CIP station: caustic, acid, hot-water and recovered-water tanks, two supply
  circuits (tanks and lines) with supply/return pumps, heaters, return
  conductivity and temperature, a standard program per object type
  (pre-rinse, caustic, intermediate rinse, acid, final rinse, optional hot
  water sanitise), phase changes by conductivity, chemical recovery and a
  record per run checked against temperature x time x concentration.
* Ammonia refrigeration: three screw compressors with slide valves, an
  evaporative condenser, an HP receiver, a pumped LP recirculator, ice-water
  and glycol chillers, and ammonia leak detection with alarm stages,
  emergency ventilation and an emergency shutdown (ESD).

Equipment names, tag keys, screens and numbers are invented from general
industry knowledge (docs/templates.md).

Run from the repository root:  python3 templates/tools/liquid_food.py [OUT] [--shift SECONDS]
`--shift` moves every schedule by SECONDS (for screenshots of a given moment;
never for the committed file). Needs PyYAML.
"""
import json
import math
import os
import re
import sys

import yaml

import scene3d as s3

OUT = os.path.join(os.path.dirname(__file__), '..', 'liquid-food', 'project.yaml')

DEV = 'food'                 # the Modbus device (simulated) and the overview screen
SIM = 'liquid-food'          # simulation profile
EPOCH = 1796083200           # 2026-12-01 00:00 UTC, the reference of counts and meters
DAY = 86400                  # the plant's schedule repeats daily
HALF = DAY // 2              # most of it repeats every 12 hours
SHIFT = next((int(a.split('=', 1)[1]) for a in sys.argv[1:] if a.startswith('--shift=')), 0)   # media only

STAGE = '#dcdfe3'
PANEL = '#eceef1'
PANEL_LINE = '#c4c9cf'
STROKE = '#4a5059'
PIPE = '#9aa1a9'
BODY = '#f5f6f8'
DARK = '#4a5059'
MUTED = '#5b636e'
INK = '#1f2328'
MILK = '#e9e4d4'       # muted product colours (ISA-101: colour sparingly)
PRODUCT = '#d9cfae'
CAUSTIC = '#a9b7c9'
ACID = '#c9b6a0'
HOTW = '#c7a9a3'
WATER = '#7d9bbf'
AMMONIA = '#9bb5a6'
GLYCOL = '#a7c1c9'
STEAM = '#b7bec7'
ALARM = '#c62828'
WARN = '#e0a526'


# ── tags, registers, simulation ─────────────────────────────────────────────

tags = []
registers = []
sim = {}
_addr = [0]


def ref(key, device=DEV):
    return f'{device}/{key}'


def tag(key, name, unit, lo, hi, *, path, sim_spec=None, bool_=False, decimals=None, alarm=None,
        cfg=None, history=None):
    """A Modbus tag of the simulated device, with its register and waveform."""
    if bool_:
        registers.append({'name': key, 'address': _addr[0], 'register_type': 'uint16', 'register_area': 'coil'})
        _addr[0] += 1
    else:
        registers.append({'name': key, 'address': _addr[0], 'register_type': 'float32', 'register_area': 'holding'})
        _addr[0] += 2
    t = {'key': key, 'device': DEV, 'name': name, 'unit': unit, 'min': float(lo), 'max': float(hi),
         'decimals': decimals if decimals is not None else (0 if bool_ else 1), 'source_type': 'modbus',
         'path': f'{DEV}/{path}'}
    source_config = dict(cfg or {})
    if history is not None:
        # a heartbeat, so a flat value still has samples for the reports
        source_config['history_deadband'] = history
        source_config['history_max_interval_secs'] = 60
    if source_config:
        t['source_config'] = source_config
    if alarm:
        t['alarm'] = alarm
    tags.append(t)
    if sim_spec is not None:
        sim[key] = sim_spec
    return ref(key)


def internal(key, name, unit, lo, hi, *, path, decimals=1, base=None):
    t = {'key': key, 'device': 'internal', 'name': name, 'unit': unit, 'min': float(lo), 'max': float(hi),
         'decimals': decimals, 'source_type': 'internal', 'path': f'{DEV}/{path}',
         'write': {'writable': True, 'min': float(lo), 'max': float(hi)}}
    if base is not None:
        t['base'] = float(base)
    tags.append(t)
    return ref(key, 'internal')


def seq(segments, phase=0, **extra):
    return {'wave': 'sequence', 'segments': segments, 'phase': phase - SHIFT, **extra}


def sine(center, amplitude, period, phase=0, **extra):
    return {'wave': 'sinusoidal', 'center': center, 'amplitude': amplitude, 'period_sec': period, 'phase': phase,
            **extra}


def const(value, **extra):
    return {'wave': 'constant', 'value': value, **extra}


def count(period, marks, start=1):
    return {'wave': 'count', 'period': period, 'epoch': EPOCH, 'phase': -SHIFT, 'start': start, 'marks': marks}


def counter(rate, start):
    return {'wave': 'counter', 'rate_per_hour': rate, 'epoch': EPOCH, 'start': start}


# ── recipe values (internal tags) the simulation follows ─────────────────────
# Product recipes: pasteuriser and mixer settings. CIP program parameters:
# per object type, temperature x concentration x time of each phase.

PRODUCTS = [
    ('Pasteurised whole milk', 1, 'Standardised whole milk, no ingredients.',
     dict(rcp_flow=10.0, rcp_hold_temp=75.0, rcp_hold_limit=72.0, rcp_hold_s=15.0, rcp_base_l=8000.0,
          rcp_sugar_kg=0.0, rcp_flavour_kg=0.0, rcp_stab_kg=0.0, rcp_fill_temp=4.0)),
    ('Chocolate milk', 2, 'Whole milk with sugar, cocoa and stabiliser; hotter and longer hold.',
     dict(rcp_flow=9.0, rcp_hold_temp=80.0, rcp_hold_limit=77.0, rcp_hold_s=20.0, rcp_base_l=7600.0,
          rcp_sugar_kg=480.0, rcp_flavour_kg=120.0, rcp_stab_kg=16.0, rcp_fill_temp=4.0)),
    ('Strawberry milk', 3, 'Whole milk with sugar, fruit flavour and stabiliser.',
     dict(rcp_flow=9.0, rcp_hold_temp=78.0, rcp_hold_limit=75.0, rcp_hold_s=20.0, rcp_base_l=7700.0,
          rcp_sugar_kg=440.0, rcp_flavour_kg=40.0, rcp_stab_kg=12.0, rcp_fill_temp=4.0)),
    ('Fruit juice drink', 4, 'Water-based drink with fruit concentrate; hot fill range.',
     dict(rcp_flow=12.0, rcp_hold_temp=90.0, rcp_hold_limit=87.0, rcp_hold_s=30.0, rcp_base_l=7000.0,
          rcp_sugar_kg=600.0, rcp_flavour_kg=300.0, rcp_stab_kg=8.0, rcp_fill_temp=6.0)),
]

# CIP object types: caustic temperature/concentration/hold, acid
# temperature/concentration/hold, sanitise temperature/hold (None: no
# sanitise in this program).
CIP_TYPES = [
    # key,  name,          ct,   cc,  ch,  at,   ac,  ah,  st,   sh
    ('silo', 'Silo',        75.0, 1.5, 10, 60.0, 0.8, 6, None, None),
    ('tank', 'Tank',        75.0, 1.5, 10, 60.0, 0.8, 6, 85.0, 5),
    ('past', 'Pasteuriser', 80.0, 2.0, 20, 70.0, 1.0, 10, 90.0, 8),
    ('line', 'Line',        75.0, 1.5, 10, 65.0, 1.0, 6, 85.0, 5),
]
# The most a recipe or a faceplate can ask for (minutes); the simulated run
# still fits its slot of the schedule.
HOLD_MAX = {'silo': (25, 15, 15), 'tank': (25, 15, 15), 'past': (40, 20, 15), 'line': (20, 12, 10)}


def cip_defaults(scale_t=0.0, scale_c=0.0, scale_h=0):
    out = {}
    for k, _, ct, cc, ch, at, ac, ah, st, sh in CIP_TYPES:
        cm, am, sm = HOLD_MAX[k]
        out[f'cip_{k}_ct'] = ct + scale_t
        out[f'cip_{k}_cc'] = round(cc + scale_c, 2)
        out[f'cip_{k}_ch'] = float(min(cm, ch + scale_h))
        out[f'cip_{k}_at'] = at + scale_t
        out[f'cip_{k}_ac'] = round(ac + scale_c / 2, 2)
        out[f'cip_{k}_ah'] = float(min(am, ah + scale_h))
        if st is not None:
            out[f'cip_{k}_st'] = st
            out[f'cip_{k}_sh'] = float(min(sm, sh + scale_h // 2))
    out['cip_front_ms'] = 20.0
    out['cip_rinse_ms'] = 1.0
    return out


CIP_PROGRAMS = [
    ('CIP standard (daily)', 1, 'Daily program for every object type.', cip_defaults()),
    ('CIP intensive (weekly)', 2, 'Weekly: 5 °C hotter, stronger chemicals, longer holds.',
     cip_defaults(5.0, 0.5, 5)),
]

DEFAULTS = {**PRODUCTS[0][3], **CIP_PROGRAMS[0][3], 'rf_suct_sp': -8.0}


def rv(key, default=None):
    return {'tag': f'internal/{key}', 'or': DEFAULTS[key] if default is None else default}


def _clamp(x, lo, hi):
    return max(lo, min(hi, x))


def ex(e):
    """A number computed from recipe tags (`{rcp_flow}` etc.); its default
    (`or`) is the expression at the first recipes' values. A plain number or
    an expression without tags stays a number."""
    if isinstance(e, (int, float)):
        return e
    if isinstance(e, dict):
        return e
    keys = re.findall(r'\{([a-z0-9_]+)\}', e)
    py = e
    for k in keys:
        py = py.replace('{' + k + '}', repr(DEFAULTS[k]))
    value = eval(py, {'__builtins__': {}}, {'clamp': _clamp, 'min': min, 'max': max})
    if not keys:
        return round(float(value), 6)
    out = e
    for k in set(keys):
        out = out.replace('{' + k + '}', '{internal/' + k + '}')
    return {'expr': out, 'or': round(float(value), 6)}


def num(e):
    """The default value of a number, expression or binding."""
    if isinstance(e, dict):
        return e['or']
    if isinstance(e, str):
        return ex(e)['or'] if '{' in e else float(eval(e, {'__builtins__': {}}, {}))
    return float(e)


def es(e):
    """An expression string of a number or expression (for sums of durations)."""
    return f'({e})' if isinstance(e, str) else repr(float(e))


class Track:
    """The segments of one register over a schedule cycle: runs placed at
    fixed starts, idle in between. Durations may be recipe expressions; the
    idle after a run takes up the rest, so the cycle keeps its length."""

    def __init__(self, period, idle):
        self.period, self.idle = period, idle
        self.items = []  # (start, [(dur, from, to, ease)], value after)

    def at(self, start, segs, after=None):
        """A run at `start`; `after`: the value held until the next run
        (default: idle)."""
        self.items.append((start, segs, after))
        return self

    def segments(self):
        out, used = [], '0'
        items = sorted(self.items, key=lambda x: x[0])
        hold = items[-1][2] if items and items[-1][2] is not None else self.idle
        for i, (start, segs, after) in enumerate(items):
            gap = f'{start} - ({used})' if i else f'{start}'
            self._add(out, gap, hold, hold)
            used = f'{start}'
            for s in segs:
                d, a, b = s[0], s[1], s[2]
                self._add(out, d, a, b, s[3] if len(s) > 3 else None)
                used += f' + {es(d)}'
            hold = after if after is not None else self.idle
        self._add(out, f'{self.period} - ({used})', hold, hold)
        total = sum(num(s[0]) for s in out)
        assert abs(total - self.period) < 1e-6, (total, self.period)
        return out

    @staticmethod
    def _add(out, d, a, b, ease=None):
        dd = ex(d) if isinstance(d, str) and '{' in d else (num(d) if isinstance(d, str) else d)
        assert num(dd) > -1e-6, f'runs overlap: {d}'
        if not isinstance(dd, dict) and dd <= 0:
            return
        seg = [dd, ex(a), ex(b)]
        if ease:
            seg.append(ease)
        out.append(seg)


# ── CIP: objects, programs, schedule ────────────────────────────────────────

# Objects a CIP circuit cleans: code, tag, description, program type.
OBJECTS = [
    (1, 'SI-101', 'Raw milk silo 1', 'silo'),
    (2, 'SI-102', 'Raw milk silo 2', 'silo'),
    (3, 'SI-103', 'Raw milk silo 3', 'silo'),
    (4, 'MX-201', 'Mixing tank', 'tank'),
    (5, 'BT-401', 'Buffer tank 1', 'tank'),
    (6, 'BT-402', 'Buffer tank 2', 'tank'),
    (7, 'PS-301', 'Pasteuriser', 'past'),
    (8, 'L-101', 'Receiving line', 'line'),
    (9, 'L-501', 'Filler line', 'line'),
]
OBJ = {o[1]: o for o in OBJECTS}
OBJ_NAMES = ['-'] + [f'{o[1]} {o[2]}' for o in OBJECTS]
TYPE_CODE = {k: i + 1 for i, (k, *_r) in enumerate(CIP_TYPES)}
TYPE_NAMES = ['-'] + [f'{t[1]} program' for t in CIP_TYPES]
CIP_STEPS = ['Idle', 'Pre-rinse', 'Caustic wash', 'Intermediate rinse', 'Acid wash', 'Final rinse',
             'Hot-water sanitise']
ROUTES = ['Drain', 'Caustic tank (recovery)', 'Acid tank (recovery)', 'Recovered-water tank', 'Hot-water tank']

R_CHEM = 150     # s from the start of a chemical phase to its temperature
R_SAN = 120
FRONT = 60       # s for the chemical front to reach the return conductivity probe
RINSE = {'silo': (300, 240, 300), 'tank': (300, 240, 300), 'past': (420, 300, 300), 'line': (240, 240, 240)}
FLOW = {'silo': 24.0, 'tank': 20.0, 'past': 15.0, 'line': 12.0}         # m³/h supply
CAUSTIC_L = {'silo': 3.5, 'tank': 3.0, 'past': 6.0, 'line': 2.5}       # concentrate dosed per run
ACID_L = {'silo': 1.6, 'tank': 1.4, 'past': 3.0, 'line': 1.2}
STEAM_KG = {'silo': (60, 35, 0), 'tank': (50, 30, 45), 'past': (120, 60, 70), 'line': (40, 25, 35)}
RECOVERED_L = {'silo': 1400, 'tank': 1100, 'past': 900, 'line': 700}

# The schedule (seconds after 00:00 UTC; repeats daily). CIP-1 cleans tanks,
# CIP-2 the pasteuriser and lines. `fail`: in the second half of the day one
# run misses its temperature and another its concentration, so the records
# show what a failed run looks like.
CIP1_RUNS = [(300, 'SI-101'), (5700, 'MX-201'), (11100, 'SI-102'), (16500, 'BT-401'), (21900, 'SI-103'),
             (27300, 'BT-402'), (32700, 'MX-201')]
CIP2_RUNS = [(300, 'PS-301'), (12700, 'L-101'), (20000, 'L-501'), (34300, 'L-101'), (38300, 'L-501')]
FAIL_TEMP = ('cip1', HALF + 11100)     # SI-102: caustic too cold
FAIL_CONC = ('cip2', HALF + 38300)     # L-501: acid too weak


def durations(kind):
    """Step durations (s) of a program: numbers or recipe expressions."""
    pre, inter, final = RINSE[kind]
    cm, am, sm = HOLD_MAX[kind]
    d = {1: pre,
         2: f'{R_CHEM} + clamp({{cip_{kind}_ch}}, 1, {cm}) * 60 + 90',
         3: inter,
         4: f'{R_CHEM} + clamp({{cip_{kind}_ah}}, 1, {am}) * 60 + 90',
         5: final}
    if kind != 'silo':
        d[6] = f'{R_SAN} + clamp({{cip_{kind}_sh}}, 1, {sm}) * 60 + 60'
    return d


def minus(d, s):
    return f'{d} - {s}' if isinstance(d, str) else d - s


def run_segments(kind, code, fail=None):
    """Segments of every CIP circuit register over one run of `kind`."""
    D = durations(kind)
    k = kind
    ct, cc, at, ac = f'{{cip_{k}_ct}}', f'{{cip_{k}_cc}}', f'{{cip_{k}_at}}', f'{{cip_{k}_ac}}'
    st = f'{{cip_{k}_st}}' if k != 'silo' else None
    hot_c = f'{ct} - 3.5' if fail == 'temp' else f'{ct} + 3'
    hot_a = f'{at} + 3'
    conc_c = f'{cc} + 0.2'
    conc_a = f'{ac} - 0.3' if fail == 'conc' else f'{ac} + 0.15'
    hot_s = f'{st} + 2.5' if st else None
    flow = FLOW[k]
    pre, inter, final = RINSE[k]
    out = {n: [] for n in ['step', 'step_min', 'hold_min', 'rt', 'st', 'cond', 'conc', 'flow', 'pt', 'sp', 'rp',
                            'route', 'sv', 'object', 'program', 'san_req', 'req_t', 'req_c', 'req_h', 'water',
                            'caustic', 'acid', 'steam', 'recovered', 't_low', 'c_low', 'result']}

    def put(name, *segs):
        out[name].extend(segs)

    water = caustic = acid = steam = rec = 0.0
    sc, sa, ss = STEAM_KG[k]
    for s, d in D.items():
        put('step', [d, s, s])
        put('step_min', [d, 0, f'({d}) / 60' if isinstance(d, str) else d / 60])
        put('object', [d, code, code])
        put('program', [d, TYPE_CODE[k], TYPE_CODE[k]])
        put('san_req', [d, int(k != 'silo'), int(k != 'silo')])
        put('flow', [d, flow, flow])
        put('pt', [d, 3.2, 3.2])
        put('sp', [d, 1, 1])
        put('rp', [d, 1, 1])
        put('result', [d, 1, 1])
        put('req_t', [d, {2: ct, 4: at, 6: st or 0}.get(s, 0), {2: ct, 4: at, 6: st or 0}.get(s, 0)])
        put('req_c', [d, {2: cc, 4: ac}.get(s, 0), {2: cc, 4: ac}.get(s, 0)])
        hk = {2: f'{{cip_{k}_ch}}', 4: f'{{cip_{k}_ah}}', 6: f'{{cip_{k}_sh}}'}.get(s, 0)
        put('req_h', [d, hk, hk])
        if s == 1:                                    # pre-rinse with recovered water, to drain
            put('rt', [d, 26, 30])
            put('st', [d, 27, 31])
            put('cond', [d, 1.6, 0.6])
            put('conc', [d, 0, 0])
            put('route', [d, 0, 0])
            put('sv', [d, 0, 0])
            put('hold_min', [d, 0, 0])
            w2 = water + flow * d / 3.6
            put('water', [d, water, w2])
            water = w2
        elif s in (2, 4):                             # caustic / acid
            hot, conc, ramp = (hot_c, conc_c, 85) if s == 2 else (hot_a, conc_a, 70)
            k_ms = 50 if s == 2 else 45                 # mS/cm per % at the reference temperature
            low = (fail == 'temp' and s == 2) or (fail == 'conc' and s == 4)
            put('rt', [R_CHEM, 30, hot, 'exp'], [minus(d, R_CHEM), hot, hot])
            put('st', [R_CHEM - 40, 31, f'{hot} + 2.5', 'exp'], [minus(d, R_CHEM - 40), f'{hot} + 2.5', f'{hot} + 2.5'])
            put('cond', [FRONT, 0.6, f'({conc}) * {k_ms}', 'exp'], [minus(d, FRONT), f'({conc}) * {k_ms}', f'({conc}) * {k_ms}'])
            put('conc', [FRONT, 0.01, conc, 'exp'], [minus(d, FRONT), conc, conc])
            put('route', [FRONT, 0, 0], [minus(d, FRONT), s // 2, s // 2])
            put('sv', [R_CHEM, ramp, ramp], [minus(d, R_CHEM), ramp - 50, ramp - 50])
            if low:
                put('hold_min', [d, 0, 0])
                flag = 't_low' if s == 2 else 'c_low'
                put(flag, [R_CHEM + 300, 0, 0], [minus(d, R_CHEM + 300), 1, 1])
                put('c_low' if flag == 't_low' else 't_low', [d, 0, 0])
            else:
                put('hold_min', [R_CHEM, 0, 0], [minus(d, R_CHEM), 0, f'(({d}) - {R_CHEM}) / 60'])
                put('t_low', [d, 0, 0])
                put('c_low', [d, 0, 0])
            put('water', [d, water, water])
            if s == 2:
                put('caustic', [d, caustic, caustic + CAUSTIC_L[k]])
                caustic += CAUSTIC_L[k]
                put('acid', [d, acid, acid])
                put('steam', [d, steam, steam + sc])
                steam += sc
            else:
                put('acid', [d, acid, acid + ACID_L[k]])
                acid += ACID_L[k]
                put('caustic', [d, caustic, caustic])
                put('steam', [d, steam, steam + sa])
                steam += sa
            put('recovered', [FRONT, rec, rec], [minus(d, FRONT), rec, rec + RECOVERED_L[k]])
            rec += RECOVERED_L[k]
            continue
        elif s in (3, 5):                             # rinses push the chemical out
            hot, conc, k_ms = (hot_c, conc_c, 50) if s == 3 else (hot_a, conc_a, 45)
            put('rt', [120, hot, 34, 'exp'], [d - 120, 34, 29])
            put('st', [80, f'{hot} + 2.5', 30, 'exp'], [d - 80, 30, 29])
            tail = 6.0 if s == 3 else 4.0
            put('cond', [FRONT, f'({conc}) * {k_ms}', tail, 'exp'], [d - FRONT, tail, 0.5 if s == 3 else 0.4])
            put('conc', [FRONT, conc, 0.1, 'exp'], [d - FRONT, 0.1, 0])
            put('route', [FRONT, s // 2 if s == 3 else 2, s // 2 if s == 3 else 2], [d - FRONT, 0 if s == 3 else 3, 0 if s == 3 else 3])
            put('sv', [d, 0, 0])
            put('hold_min', [d, 0, 0])
            w2 = water + flow * d / 3.6
            put('water', [d, water, w2])
            water = w2
            put('recovered', [FRONT, rec, rec + 150], [d - FRONT, rec + 150, rec + 150])
            rec += 150
        else:                                         # hot-water sanitise
            put('rt', [R_SAN, 28, hot_s, 'exp'], [minus(d, R_SAN), hot_s, hot_s])
            put('st', [R_SAN - 30, 29, f'{hot_s} + 2.5', 'exp'], [minus(d, R_SAN - 30), f'{hot_s} + 2.5', f'{hot_s} + 2.5'])
            put('cond', [d, 0.4, 0.3])
            put('conc', [d, 0, 0])
            put('route', [d, 4, 4])
            put('sv', [R_SAN, 90, 90], [minus(d, R_SAN), 40, 40])
            put('hold_min', [R_SAN, 0, 0], [minus(d, R_SAN), 0, f'(({d}) - {R_SAN}) / 60'])
            put('water', [d, water, water])
            put('steam', [d, steam, steam + ss])
            steam += ss
        for n in ('t_low', 'c_low'):
            put(n, [d, 0, 0])
        for n, v in (('caustic', caustic), ('acid', acid)):
            put(n, [d, v, v])
        if s != 6:
            put('steam', [d, steam, steam])
        if s == 1:
            put('recovered', [d, rec, rec])
        if s == 6:
            put('recovered', [d, rec, rec])
    # the record's result stays shown until the next run starts
    return out, (3 if fail else 2)


def cip_tracks(line, runs):
    """Tracks of a circuit's registers over the day, from its run list."""
    idle = {'step': 0, 'step_min': 0, 'hold_min': 0, 'rt': 26, 'st': 26, 'cond': 0.3, 'conc': 0, 'flow': 0,
            'pt': 0.2, 'sp': 0, 'rp': 0, 'route': 0, 'sv': 0, 'object': 0, 'program': 0, 'san_req': 0,
            'req_t': 0, 'req_c': 0, 'req_h': 0, 'water': 0, 'caustic': 0, 'acid': 0, 'steam': 0,
            'recovered': 0, 't_low': 0, 'c_low': 0, 'result': 0}
    tracks = {n: Track(DAY, v) for n, v in idle.items()}
    results = []
    for half in (0, HALF):
        for start, obj in runs:
            t0 = half + start
            fail = None
            if (line, t0) == FAIL_TEMP:
                fail = 'temp'
            elif (line, t0) == FAIL_CONC:
                fail = 'conc'
            segs, result = run_segments(OBJ[obj][3], OBJ[obj][0], fail)
            total = None
            for n, ss in segs.items():
                d = sum(num(x[0]) for x in ss)
                assert total is None or abs(d - total) < 1e-6, (obj, n, d, total)
                total = d
                tracks[n].at(t0, ss, after=result if n == 'result' else None)
            results.append((t0, result))
    return tracks, results


# ── Area 100: raw receiving and silos ───────────────────────────────────────
# Half-day schedule (repeats twice a day). A silo is emptied before its CIP,
# cleaned by CIP-1, then filled from tankers and drawn by the mixer.
SILO_CIP = {'si101': 0, 'si102': 10800, 'si103': 21600}
RX_WINDOWS = [(5400, 12600, 'si101'), (16200, 23400, 'si102'), (27000, 34200, 'si103')]
SILO_FULL = 88.0
SILO_M3 = 30.0
RX_M3H = SILO_FULL / 100 * SILO_M3 / 2.0      # a silo fills in 2 h

A = 'receiving'
RX = dict(
    ft101=tag('ft101_flow', 'FT-101 raw milk receiving flow', 'm³/h', 0, 30, path=f'{A}/ft101/flow', history=0.1,
              sim_spec=seq(Track(HALF, 0).at(5400, [[7200, RX_M3H, RX_M3H]]).at(16200, [[7200, RX_M3H, RX_M3H]])
                           .at(27000, [[7200, RX_M3H, RX_M3H]]).segments(), noise=0.15, min=0)),
    p101=tag('p101_run', 'P-101 receiving pump running', '', 0, 1, path=f'{A}/p101/run', bool_=True,
             sim_spec=seq(Track(HALF, 0).at(5400, [[7200, 1, 1]]).at(16200, [[7200, 1, 1]])
                          .at(27000, [[7200, 1, 1]]).segments())),
    tt101=tag('tt101_tt', 'TT-101 raw milk after cooler E-101', '°C', 0, 20, path=f'{A}/e101/outlet', history=0.1,
              sim_spec=sine(3.6, 0.3, 2700, noise=0.05),
              alarm={'warn': 6.0, 'crit': 8.0, 'deadband': 0.2, 'on_delay_secs': 30,
                     'action': 'Raw milk too warm after the cooler: check the ice-water flow to E-101 and the ice-water temperature; hold the tanker if it stays above 8 °C.'}),
    target=tag('rx_target', 'Receiving into silo', '', 0, 3, path=f'{A}/target', decimals=0,
               sim_spec=seq(Track(HALF, 0).at(5400, [[7200, 1, 1]]).at(16200, [[7200, 2, 2]])
                            .at(27000, [[7200, 3, 3]]).segments())),
)
SILO_STATES = ['Empty', 'Filling', 'Holding', 'Emptying', 'CIP']
SILOS = {}
for i, (u, c) in enumerate(SILO_CIP.items()):
    name = f'SI-10{i + 1}'
    p = f'{A}/{u}'
    # local profile from the start of this silo's CIP slot
    prof_l = [[5400, 0, 0], [7200, 0, SILO_FULL], [5400, SILO_FULL, SILO_FULL], [21600, SILO_FULL, 3], [3600, 3, 0]]
    prof_s = [[5400, 4, 4], [7200, 1, 1], [5400, 2, 2], [21600, 3, 3], [3600, 0, 0]]
    prof_t = [[5400, 4.8, 5.0], [7200, 4.0, 3.8], [5400, 3.8, 3.9], [21600, 3.9, 4.1], [3600, 4.1, 4.6]]
    SILOS[u] = dict(
        name=name,
        lt=tag(f'{u}_lt', f'{name} level', '%', 0, 100, path=f'{p}/level', history=0.2,
               sim_spec=seq(prof_l, -c, noise=0.05, min=0, max=100),
               alarm={'warn': 92.0, 'crit': 96.0, 'deadband': 0.5,
                      'action': f'{name} nearly full: switch receiving to another silo.'}),
        tt=tag(f'{u}_tt', f'{name} milk temperature', '°C', 0, 20, path=f'{p}/temperature', history=0.1,
               sim_spec=seq(prof_t, -c, noise=0.05),
               alarm={'warn': 6.0, 'crit': 7.0, 'deadband': 0.2, 'on_delay_secs': 60,
                      'action': f'{name} milk warming: check the silo jacket glycol and the agitator; process it first.'}),
        state=tag(f'{u}_state', f'{name} state', '', 0, 4, path=f'{p}/state', decimals=0,
                  sim_spec=seq(prof_s, -c)),
        agit=tag(f'{u}_agit', f'{name} agitator running', '', 0, 1, path=f'{p}/agitator', bool_=True,
                 sim_spec=seq([[5400, 0, 0], [7200, 1, 1], [5400, 1, 1], [21600, 1, 1], [3600, 0, 0]], -c)),
    )

# ── Area 200: mixing tank MX-201 (recipe batching) ──────────────────────────
A = 'mixing'
MIX_STEPS = [('Fill base', 900), ('Dosing ingredients', 600), ('Mixing', 900), ('QC hold', 300), ('Transfer', 900)]
MIX_T = sum(d for _, d in MIX_STEPS)          # 3600 s
MIX_NAMES = ['Idle'] + [n for n, _ in MIX_STEPS]
MIX_STARTS = [0, 10800, 14400, 18000, 21600, 25200, 28800, 36000, 39600]   # half-day; CIP at 5700 and 32700
assert all(b - a >= MIX_T for a, b in zip(MIX_STARTS, MIX_STARTS[1:]))


def mix_track(idle, segs):
    t = Track(HALF, idle)
    for s in MIX_STARTS:
        t.at(s, segs)
    return t.segments()


def per_step(values):
    return [[d, v, v] for (_, d), v in zip(MIX_STEPS, values)]


d = [x for _, x in MIX_STEPS]
BASE = '{rcp_base_l}'
MX = dict(
    product=tag('mx201_product', 'MX-201 product (recipe number)', '', 0, 99, path=f'{A}/mx201/product', decimals=0,
                history=0.5, sim_spec=const(rv('rcp_number', 1.0))),
    batch=tag('mx201_batch', 'MX-201 batch number', '', 0, 999999, path=f'{A}/mx201/batch', decimals=0,
              sim_spec=count(HALF, MIX_STARTS)),
    lt=tag('mx201_lt', 'MX-201 level', '%', 0, 100, path=f'{A}/mx201/level', decimals=0, history=0.5,
           sim_spec=seq(mix_track(0, [[d[0], 0, ex(f'{BASE} / 120')], [d[1], ex(f'{BASE} / 120'), ex(f'({BASE} + {{rcp_sugar_kg}} * 0.6 + {{rcp_flavour_kg}}) / 120')],
                                      [d[2] + d[3], ex(f'({BASE} + {{rcp_sugar_kg}} * 0.6 + {{rcp_flavour_kg}}) / 120'), ex(f'({BASE} + {{rcp_sugar_kg}} * 0.6 + {{rcp_flavour_kg}}) / 120')],
                                      [d[4], ex(f'({BASE} + {{rcp_sugar_kg}} * 0.6 + {{rcp_flavour_kg}}) / 120'), 0]]), noise=0.2, min=0, max=100),
           alarm={'warn': 90.0, 'crit': 95.0, 'deadband': 1.0,
                  'action': 'Mixing tank nearly full: stop the base fill and check the level transmitter.'}),
    step=tag('mx201_step', 'MX-201 batch step', '', 0, 5, path=f'{A}/mx201/step', decimals=0,
             sim_spec=seq(mix_track(0, per_step([1, 2, 3, 4, 5]))),
             cfg={'batch': {
                 'unit': 'MX-201', 'kind': 'mixing', 'title': 'Mixing batch', 'report_title': 'Mixing batches',
                 'steps': MIX_NAMES, 'start_step': 1, 'number': ref('mx201_batch'),
                 'values': [
                     {'name': 'Product', 'tag': ref('mx201_product'), 'agg': 'last',
                      'names': ['-'] + [p[0] for p in PRODUCTS]},
                     {'name': 'Base liquid', 'tag': ref('mx201_base_l'), 'agg': 'max', 'unit': 'L', 'daily': 'sum'},
                     {'name': 'Sugar', 'tag': ref('mx201_sugar_kg'), 'agg': 'max', 'unit': 'kg', 'daily': 'sum'},
                     {'name': 'Flavour / concentrate', 'tag': ref('mx201_flavour_kg'), 'agg': 'max', 'unit': 'kg',
                      'daily': 'sum'},
                     {'name': 'Stabiliser', 'tag': ref('mx201_stab_kg'), 'agg': 'max', 'unit': 'kg', 'daily': 'sum'},
                     {'name': 'Batch temperature', 'tag': ref('mx201_tt'), 'agg': 'avg', 'unit': '°C', 'daily': 'avg'},
                 ]}}),
    step_min=tag('mx201_step_min', 'MX-201 time in step', 'min', 0, 60, path=f'{A}/mx201/step_time',
                 sim_spec=seq(mix_track(0, [[x, 0, x / 60] for x in d])), history=0.5),
    tt=tag('mx201_tt', 'MX-201 temperature', '°C', 0, 30, path=f'{A}/mx201/temperature', history=0.1,
           sim_spec=seq(mix_track(8, [[d[0], 8, 4.5], [d[1], 4.5, 6.5], [d[2], 6.5, 6.0], [d[3], 6.0, 6.0], [d[4], 6.0, 6.5]]),
                        noise=0.05)),
    agit=tag('mx201_agit', 'MX-201 agitator running', '', 0, 1, path=f'{A}/mx201/agitator', bool_=True,
             sim_spec=seq(mix_track(0, per_step([0, 1, 1, 1, 1])))),
    base=tag('mx201_base_l', 'MX-201 base liquid this batch', 'L', 0, 12000, path=f'{A}/mx201/base', decimals=0,
             history=5, sim_spec=seq(mix_track(0, [[d[0], 0, ex(BASE)], [sum(d[1:]), ex(BASE), ex(BASE)]]), min=0)),
    sugar=tag('mx201_sugar_kg', 'MX-201 sugar dosed this batch', 'kg', 0, 1000, path=f'{A}/mx201/sugar', decimals=0,
              history=1, sim_spec=seq(mix_track(0, [[d[0], 0, 0], [d[1], 0, ex('{rcp_sugar_kg}')],
                                                    [sum(d[2:]), ex('{rcp_sugar_kg}'), ex('{rcp_sugar_kg}')]]), min=0)),
    flavour=tag('mx201_flavour_kg', 'MX-201 flavour / concentrate dosed this batch', 'kg', 0, 600,
                path=f'{A}/mx201/flavour', decimals=0, history=1,
                sim_spec=seq(mix_track(0, [[d[0], 0, 0], [d[1], 0, ex('{rcp_flavour_kg}')],
                                           [sum(d[2:]), ex('{rcp_flavour_kg}'), ex('{rcp_flavour_kg}')]]), min=0)),
    stab=tag('mx201_stab_kg', 'MX-201 stabiliser dosed this batch', 'kg', 0, 50, path=f'{A}/mx201/stabiliser',
             decimals=1, history=0.2,
             sim_spec=seq(mix_track(0, [[d[0], 0, 0], [d[1], 0, ex('{rcp_stab_kg}')],
                                        [sum(d[2:]), ex('{rcp_stab_kg}'), ex('{rcp_stab_kg}')]]), min=0)),
    feeder=tag('sc201_run', 'SC-201 powder feeder running', '', 0, 1, path=f'{A}/sc201/run', bool_=True,
               sim_spec=seq(mix_track(0, per_step([0, 1, 0, 0, 0])))),
    p201=tag('p201_run', 'P-201 transfer pump running', '', 0, 1, path=f'{A}/p201/run', bool_=True,
             sim_spec=seq(mix_track(0, per_step([0, 0, 0, 0, 1])))),
)

# ── Area 300: HTST pasteuriser PS-301 ────────────────────────────────────────
A = 'pasteuriser'
PS_STATES = ['Stopped', 'Startup', 'Production', 'Divert', 'CIP']
DIVERTS = [14000, 25000, 36500]          # half-day; the holding tube dips below the legal limit
DV_AT, DV_LEN = 18, 87                   # the valve diverts 18 s into a dip (below the limit), for 87 s
HT = '{rcp_hold_temp}'
LIM = '{rcp_hold_limit}'
FLW = '{rcp_flow}'


def ps_track(production, stop_cip_startup, divert=None):
    """Half-day pasteuriser track: production (idle value), stop + CIP +
    startup from 00:00 (7200 s), and a segment list for each divert dip."""
    t = Track(HALF, production).at(0, stop_cip_startup)
    for s in DIVERTS:
        if divert is not None:
            t.at(s, divert)
    return t.segments()


DIP = [[40, HT, f'{LIM} - 0.8', 'exp'], [30, f'{LIM} - 0.8', f'{LIM} - 0.8'], [60, f'{LIM} - 0.8', HT, 'exp']]
FDV_SEGS = [[DV_AT, 0, 0], [DV_LEN, 1, 1]]
PS = dict(
    state=tag('ps301_state', 'PS-301 state', '', 0, 4, path=f'{A}/ps301/state', decimals=0,
              sim_spec=seq(ps_track(2, [[300, 0, 0], [6300, 4, 4], [600, 1, 1]], [[DV_AT, 2, 2], [DV_LEN, 3, 3]]))),
    on=tag('ps301_on', 'PS-301 in production', '', 0, 1, path=f'{A}/ps301/in_production', bool_=True,
           sim_spec=seq(ps_track(1, [[6900, 0, 0], [300, 0, 0]]))),
    product=tag('ps301_product', 'PS-301 product (recipe number)', '', 0, 99, path=f'{A}/ps301/product', decimals=0,
                history=0.5, sim_spec=const(rv('rcp_number', 1.0))),
    bt=tag('bt301_lt', 'BT-301 balance tank level', '%', 0, 100, path=f'{A}/bt301/level', decimals=0, history=0.5,
           sim_spec=seq(ps_track(55, [[300, 30, 30], [6300, 40, 40], [600, 40, 55]], [[DV_AT, 55, 55], [DV_LEN, 55, 68], [25, 68, 55]]),
                        noise=0.4, min=0, max=100),
           alarm={'warn': 85.0, 'low_warn': 15.0, 'deadband': 1.0,
                  'action': 'Balance tank off level: check the feed valve; while diverting, product returns here.'}),
    ft=tag('ft301_flow', 'FT-301 pasteuriser flow', 'm³/h', 0, 20, path=f'{A}/ft301/flow', decimals=2, history=0.05,
           sim_spec=seq(ps_track(ex(FLW), [[300, 0, 0], [6300, 15, 15], [600, ex(FLW), ex(FLW)]]), noise=0.03, min=0)),
    fwd=tag('ps301_fwd_flow', 'PS-301 forward flow to buffer tanks', 'm³/h', 0, 20, path=f'{A}/ps301/forward_flow',
            decimals=2, history=0.05,
            sim_spec=seq(ps_track(ex(FLW), [[7200, 0, 0]], [[DV_AT, ex(FLW), ex(FLW)], [DV_LEN, 0, 0]]), noise=0.03, min=0)),
    div=tag('ps301_div_flow', 'PS-301 divert flow to balance tank', 'm³/h', 0, 20, path=f'{A}/ps301/divert_flow',
            decimals=2, history=0.05,
            sim_spec=seq(ps_track(0, [[7200, 0, 0]], [[DV_AT, 0, 0], [DV_LEN, ex(FLW), ex(FLW)]]), min=0)),
    t_raw=tag('tt301_tt', 'TT-301 raw product in', '°C', 0, 100, path=f'{A}/tt301/temperature', history=0.1,
              sim_spec=sine(5.5, 0.3, 1800, noise=0.05)),
    t_regen=tag('tt302_tt', 'TT-302 after regeneration (preheated)', '°C', 0, 120, path=f'{A}/tt302/temperature',
                history=0.2, sim_spec=seq(ps_track(ex(f'{HT} * 0.9 - 2'), [[300, 25, 25], [6300, 70, 70], [600, 70, ex(f'{HT} * 0.9 - 2')]]),
                                          noise=0.1)),
    t_heat=tag('tt303_tt', 'TT-303 heating section outlet', '°C', 0, 120, path=f'{A}/tt303/temperature', history=0.1,
               sim_spec=seq(ps_track(ex(f'{HT} + 0.8'), [[300, 25, 25], [600, 25, 83, 'exp'], [5100, 83, 83], [600, 83, 30],
                                                        [600, 30, ex(f'{HT} + 0.8'), 'exp']],
                                     [[40, ex(f'{HT} + 0.8'), ex(f'{LIM} - 0.2'), 'exp'], [30, ex(f'{LIM} - 0.2'), ex(f'{LIM} - 0.2')],
                                      [60, ex(f'{LIM} - 0.2'), ex(f'{HT} + 0.8'), 'exp']]), noise=0.05)),
    t_hold=tag('tt304_tt', 'TT-304 holding tube outlet (legal)', '°C', 0, 120, path=f'{A}/tt304/temperature',
               history=0.05,
               sim_spec=seq(ps_track(ex(HT), [[300, 25, 25], [600, 25, 82, 'exp'], [5100, 82, 82], [600, 82, 30],
                                              [600, 30, ex(HT), 'exp']], DIP), noise=0.05)),
    tic_sp=tag('tic304_sp', 'TIC-304 holding temperature setpoint', '°C', 0, 120, path=f'{A}/tic304/sp',
               sim_spec=const(rv('rcp_hold_temp'))),
    tic_cv=tag('tic304_cv', 'TIC-304 hot-water valve output', '%', 0, 100, path=f'{A}/tic304/cv', decimals=0,
               history=1.0, sim_spec=seq(ps_track(46, [[300, 0, 0], [6300, 60, 60], [600, 80, 50]],
                                                  [[40, 46, 85], [30, 85, 85], [60, 85, 46]]), noise=0.8, min=0, max=100)),
    limit=tag('ps301_limit', 'PS-301 legal divert limit', '°C', 0, 120, path=f'{A}/ps301/divert_limit',
              sim_spec=const(rv('rcp_hold_limit'))),
    t_hw=tag('tt305_tt', 'TT-305 hot-water circuit', '°C', 0, 120, path=f'{A}/tt305/temperature', history=0.2,
             sim_spec=seq(ps_track(ex(f'{HT} + 3'), [[300, 30, 30], [6300, 86, 86], [600, 86, ex(f'{HT} + 3')]]), noise=0.1)),
    t_cool=tag('tt306_tt', 'TT-306 after regeneration (cooling side)', '°C', 0, 100, path=f'{A}/tt306/temperature',
               history=0.2, sim_spec=seq(ps_track(18, [[300, 25, 25], [6300, 60, 60], [600, 40, 18]]), noise=0.1)),
    t_out=tag('tt307_tt', 'TT-307 product out (after ice-water section)', '°C', 0, 50, path=f'{A}/tt307/temperature',
              history=0.1, sim_spec=seq(ps_track(ex('{rcp_fill_temp}'), [[300, 20, 20], [6300, 30, 30], [600, 30, ex('{rcp_fill_temp}'), 'exp']]),
                                        noise=0.05)),
    fdv=tag('fdv301_pos', 'FDV-301 flow-diversion valve (1 divert)', '', 0, 1, path=f'{A}/fdv301/position', bool_=True,
            sim_spec=seq(ps_track(0, [[7200, 0, 0]], FDV_SEGS)),
            alarm={'crit': 1.0,
                   'action': 'Pasteuriser diverting: the holding tube is below the legal temperature. Product returns to the balance tank; check TIC-304, the hot-water circuit and the steam; do not force forward flow.'},
            cfg={'batch': {
                'unit': 'PS-301', 'kind': 'divert', 'title': 'Divert', 'report_title': 'Pasteuriser divert log',
                'steps': ['Forward', 'Divert'], 'start_step': 1, 'number': ref('ps301_divert_no'),
                'values': [
                    {'name': 'Product', 'tag': ref('ps301_product'), 'agg': 'last',
                     'names': ['-'] + [p[0] for p in PRODUCTS]},
                    {'name': 'Lowest holding temperature', 'tag': ref('tt304_tt'), 'agg': 'min', 'unit': '°C',
                     'daily': 'min'},
                    {'name': 'Legal limit', 'tag': ref('ps301_limit'), 'agg': 'last', 'unit': '°C', 'daily': 'max'},
                    {'name': 'Volume diverted', 'tag': ref('ps301_div_l'), 'agg': 'max', 'unit': 'L', 'daily': 'sum'},
                ]}}),
    div_no=tag('ps301_divert_no', 'PS-301 divert number', '', 0, 999999, path=f'{A}/ps301/divert_number', decimals=0,
               sim_spec=count(HALF, [s + DV_AT for s in DIVERTS])),
    div_l=tag('ps301_div_l', 'PS-301 volume diverted this divert', 'L', 0, 2000, path=f'{A}/ps301/divert_volume',
              decimals=0, history=2,
              sim_spec=seq(ps_track(0, [[7200, 0, 0]], [[DV_AT, 0, 0], [DV_LEN, 0, ex(f'{FLW} * {DV_LEN} / 3.6')]]), min=0)),
    hold_s=tag('ps301_hold_s', 'PS-301 holding time', 's', 0, 60, path=f'{A}/ps301/holding_time',
               sim_spec=seq(ps_track(ex('{rcp_hold_s} + 1.5'), [[7200, 0, 0]]), noise=0.05, min=0)),
    regen=tag('ps301_regen', 'PS-301 regeneration', '%', 0, 100, path=f'{A}/ps301/regeneration', decimals=0,
              sim_spec=sine(90, 0.6, 7200)),
    pdt=tag('pdt301_dp', 'PDT-301 pasteurised over raw pressure', 'bar', 0, 3, path=f'{A}/pdt301/dp', decimals=2,
            history=0.03, sim_spec=sine(0.95, 0.06, 1500, noise=0.01),
            alarm={'low_warn': 0.6, 'low_crit': 0.4, 'deadband': 0.03,
                   'action': 'Pressure difference too low: raw product could leak into pasteurised product. Check the booster pump; divert until it is back.'}),
    hom_pt=tag('h301_pt', 'H-301 homogeniser pressure', 'bar', 0, 300, path=f'{A}/h301/pressure', decimals=0,
               history=2, sim_spec=seq(ps_track(180, [[300, 0, 0], [6300, 0, 0], [600, 0, 180]]), noise=1.5, min=0)),
    hom_run=tag('h301_run', 'H-301 homogeniser running', '', 0, 1, path=f'{A}/h301/run', bool_=True,
                sim_spec=seq(ps_track(1, [[6600, 0, 0], [600, 1, 1]]))),
    steam=tag('ps301_steam_kgh', 'PS-301 hot-water set steam', 'kg/h', 0, 1000, path=f'{A}/ps301/steam', decimals=0,
              history=3, sim_spec=seq(ps_track(ex(f'{FLW} * ({HT} - 60) * 2.2'), [[300, 0, 0], [6300, 180, 180], [600, 250, 250]]),
                                      noise=3, min=0)),
)

# ── Area 400: buffer tanks and filler ────────────────────────────────────────
A = 'filling'
FILL_STOPS = [(20000 - 300, 2700), (38300 - 300, 2700)]     # filler line L-501 in CIP


def filler_track(run, stop):
    t = Track(HALF, run)
    for s, dd in FILL_STOPS:
        t.at(s, [[dd, stop, stop]])
    return t.segments()


FL = dict(
    bt401_lt=tag('bt401_lt', 'BT-401 buffer tank 1 level', '%', 0, 100, path=f'{A}/bt401/level', decimals=0, history=0.5,
                 sim_spec=seq([[16200, 60, 5], [300, 5, 0], [3300, 0, 0], [HALF - 19800, 0, 60]], 0, noise=0.2, min=0),
                 alarm={'warn': 92.0, 'deadband': 1.0, 'action': 'Buffer tank full: slow the pasteuriser or start the filler.'}),
    bt401_tt=tag('bt401_tt', 'BT-401 product temperature', '°C', 0, 20, path=f'{A}/bt401/temperature', history=0.1,
                 sim_spec=sine(4.2, 0.2, 3000, noise=0.03),
                 alarm={'warn': 6.0, 'crit': 7.0, 'deadband': 0.2, 'on_delay_secs': 60,
                        'action': 'Pasteurised product warming in the buffer tank: check the glycol to the jacket.'}),
    bt402_lt=tag('bt402_lt', 'BT-402 buffer tank 2 level', '%', 0, 100, path=f'{A}/bt402/level', decimals=0, history=0.5,
                 sim_spec=seq([[27000, 40, 5], [300, 5, 0], [3300, 0, 0], [HALF - 30600, 0, 40]], 0, noise=0.2, min=0),
                 alarm={'warn': 92.0, 'deadband': 1.0, 'action': 'Buffer tank full: slow the pasteuriser or start the filler.'}),
    bt402_tt=tag('bt402_tt', 'BT-402 product temperature', '°C', 0, 20, path=f'{A}/bt402/temperature', history=0.1,
                 sim_spec=sine(4.3, 0.2, 3300, noise=0.03),
                 alarm={'warn': 6.0, 'crit': 7.0, 'deadband': 0.2, 'on_delay_secs': 60,
                        'action': 'Pasteurised product warming in the buffer tank: check the glycol to the jacket.'}),
    ft501_lt=tag('ft501_lt', 'FT-501 filler bowl level', '%', 0, 100, path=f'{A}/ft501/level', decimals=0, history=0.5,
                 sim_spec=seq(filler_track(55, 0), noise=1.0, min=0)),
    run=tag('f501_run', 'F-501 filler running', '', 0, 1, path=f'{A}/f501/run', bool_=True,
            sim_spec=seq(filler_track(1, 0))),
    speed=tag('f501_speed', 'F-501 filling speed', 'bottles/h', 0, 15000, path=f'{A}/f501/speed', decimals=0,
              history=50, sim_spec=seq(filler_track(9000, 0), noise=40, min=0)),
    flow=tag('f501_flow', 'F-501 product filled', 'm³/h', 0, 20, path=f'{A}/f501/flow', decimals=2, history=0.05,
             sim_spec=seq(filler_track(9.0, 0), noise=0.04, min=0)),
    bottles=tag('f501_count', 'F-501 bottle counter', 'bottles', 0, 1e10, path=f'{A}/f501/counter', decimals=0,
                history=100, sim_spec=counter(9000 * (HALF - 5400) / HALF, 41_000_000)),
)

# ── Area 600: CIP station ────────────────────────────────────────────────────
A = 'cip'
ST = dict(
    tk601_lt=tag('tk601_lt', 'TK-601 caustic tank level', '%', 0, 100, path=f'{A}/tk601/level', decimals=0, history=0.5,
                 sim_spec=sine(68, 6, 5400, noise=0.2),
                 alarm={'low_warn': 30.0, 'low_crit': 15.0, 'deadband': 1.0,
                        'action': 'Caustic tank low: top up with water and concentrate before the next run, or the supply pump loses suction.'}),
    tk601_tt=tag('tk601_tt', 'TK-601 caustic temperature', '°C', 0, 100, path=f'{A}/tk601/temperature', history=0.2,
                 sim_spec=sine(78, 1.0, 3600, noise=0.1)),
    tk601_cc=tag('tk601_conc', 'TK-601 caustic concentration', '%', 0, 4, path=f'{A}/tk601/concentration', decimals=2,
                 history=0.01, sim_spec=seq([[9000, 2.15, 1.85], [1800, 1.85, 2.15]], 0, noise=0.01),
                 alarm={'low_warn': 1.7, 'low_crit': 1.5, 'deadband': 0.02,
                        'action': 'Caustic weak: check the concentrate dosing pump P-601D and the concentrate drum.'}),
    p601d=tag('p601d_run', 'P-601D caustic concentrate dosing', '', 0, 1, path=f'{A}/p601d/run', bool_=True,
              sim_spec=seq([[9000, 0, 0], [1800, 1, 1]], 0)),
    tk602_lt=tag('tk602_lt', 'TK-602 acid tank level', '%', 0, 100, path=f'{A}/tk602/level', decimals=0, history=0.5,
                 sim_spec=sine(62, 5, 6300, noise=0.2),
                 alarm={'low_warn': 30.0, 'low_crit': 15.0, 'deadband': 1.0,
                        'action': 'Acid tank low: top up before the next run.'}),
    tk602_tt=tag('tk602_tt', 'TK-602 acid temperature', '°C', 0, 100, path=f'{A}/tk602/temperature', history=0.2,
                 sim_spec=sine(66, 0.8, 4000, noise=0.1)),
    tk602_cc=tag('tk602_conc', 'TK-602 acid concentration', '%', 0, 3, path=f'{A}/tk602/concentration', decimals=2,
                 history=0.01, sim_spec=seq([[12600, 1.25, 1.02], [1800, 1.02, 1.25]], 0, noise=0.01),
                 alarm={'low_warn': 0.9, 'low_crit': 0.8, 'deadband': 0.02,
                        'action': 'Acid weak: check the concentrate dosing pump P-602D and the concentrate drum.'}),
    p602d=tag('p602d_run', 'P-602D acid concentrate dosing', '', 0, 1, path=f'{A}/p602d/run', bool_=True,
              sim_spec=seq([[12600, 0, 0], [1800, 1, 1]], 0)),
    tk603_lt=tag('tk603_lt', 'TK-603 hot-water tank level', '%', 0, 100, path=f'{A}/tk603/level', decimals=0, history=0.5,
                 sim_spec=sine(72, 4, 4800, noise=0.2)),
    tk603_tt=tag('tk603_tt', 'TK-603 hot-water temperature', '°C', 0, 100, path=f'{A}/tk603/temperature', history=0.2,
                 sim_spec=sine(91, 0.8, 3000, noise=0.1),
                 alarm={'low_warn': 85.0, 'deadband': 0.5,
                        'action': 'Hot water too cold for sanitising: check the steam to the hot-water tank heater.'}),
    tk604_lt=tag('tk604_lt', 'TK-604 recovered-water tank level', '%', 0, 100, path=f'{A}/tk604/level', decimals=0,
                 history=0.5, sim_spec=sine(48, 12, 6000, noise=0.2),
                 alarm={'warn': 92.0, 'deadband': 1.0,
                        'action': 'Recovered-water tank full: the final rinse now goes to drain; use it for pre-rinses.'}),
    ibc_c=tag('ibc601_lt', 'IBC-601 caustic concentrate level', '%', 0, 100, path=f'{A}/ibc601/level', decimals=0,
              history=0.5, sim_spec=seq([[DAY * 3, 80, 12], [3600, 12, 80]], 0),
              alarm={'low_warn': 15.0, 'low_crit': 5.0, 'deadband': 1.0,
                     'action': 'Caustic concentrate drum nearly empty: change the drum.'}),
    ibc_a=tag('ibc602_lt', 'IBC-602 acid concentrate level', '%', 0, 100, path=f'{A}/ibc602/level', decimals=0,
              history=0.5, sim_spec=seq([[DAY * 4, 85, 20], [3600, 20, 85]], 0),
              alarm={'low_warn': 15.0, 'low_crit': 5.0, 'deadband': 1.0,
                     'action': 'Acid concentrate drum nearly empty: change the drum.'}),
)

CIP = {}
CIP_RESULTS = ['No run yet', 'Running', 'Passed', 'FAILED']
for line, runs, n, label in [('cip1', CIP1_RUNS, 1, 'tanks and silos'), ('cip2', CIP2_RUNS, 2, 'pasteuriser and lines')]:
    tracks, results = cip_tracks(line, runs)
    U = f'CIP-{n}'
    p = f'{A}/{line}'
    i0 = 600 + n * 10     # instrument numbers 61x / 62x
    marks = sorted(t for t, _ in results)

    def S(name, **kw):
        return seq(tracks[name].segments(), **kw)

    def r(k):
        return ref(f'{line}_{k}')

    batch = {
        'unit': U, 'kind': 'cip', 'title': 'CIP run', 'report_title': 'Daily CIP summary',
        'steps': CIP_STEPS, 'start_step': 1, 'number': r('run'),
        'values': [
            {'name': 'Object', 'tag': r('object'), 'agg': 'last', 'names': OBJ_NAMES},
            {'name': 'Program', 'tag': r('program'), 'agg': 'last', 'names': TYPE_NAMES},
            {'name': 'Water used', 'tag': r('water_l'), 'agg': 'max', 'unit': 'L', 'daily': 'sum'},
            {'name': 'Caustic concentrate', 'tag': r('caustic_l'), 'agg': 'max', 'unit': 'L', 'daily': 'sum'},
            {'name': 'Acid concentrate', 'tag': r('acid_l'), 'agg': 'max', 'unit': 'L', 'daily': 'sum'},
            {'name': 'Steam', 'tag': r('steam_kg'), 'agg': 'max', 'unit': 'kg', 'daily': 'sum'},
            {'name': 'Recovered to tanks', 'tag': r('recovered_l'), 'agg': 'max', 'unit': 'L', 'daily': 'sum'},
        ],
        # Food-safety checks: each chemical phase must hold its temperature
        # and concentration for its time (the active program's values, which
        # the PLC publishes while the phase runs).
        'checks': [
            {'name': 'Caustic wash', 'step': 2, 'hold_tag': r('req_hold'), 'conditions': [
                {'name': 'Return temperature', 'tag': r('return_tt'), 'min_tag': r('req_tt')},
                {'name': 'Caustic concentration', 'tag': r('conc'), 'min_tag': r('req_conc')}]},
            {'name': 'Acid wash', 'step': 4, 'hold_tag': r('req_hold'), 'conditions': [
                {'name': 'Return temperature', 'tag': r('return_tt'), 'min_tag': r('req_tt')},
                {'name': 'Acid concentration', 'tag': r('conc'), 'min_tag': r('req_conc')}]},
            {'name': 'Hot-water sanitise', 'step': 6, 'required': r('san_req'), 'hold_tag': r('req_hold'),
             'conditions': [{'name': 'Return temperature', 'tag': r('return_tt'), 'min_tag': r('req_tt')}]},
        ],
    }
    CIP[line] = dict(
        name=U, label=label,
        step=tag(f'{line}_step', f'{U} phase', '', 0, 6, path=f'{p}/phase', decimals=0, sim_spec=S('step'),
                 cfg={'batch': batch}),
        run=tag(f'{line}_run', f'{U} run number', '', 0, 999999, path=f'{p}/run', decimals=0,
                sim_spec=count(DAY, marks)),
        obj=tag(f'{line}_object', f'{U} object cleaned', '', 0, 9, path=f'{p}/object', decimals=0, history=0.5,
                sim_spec=S('object')),
        prog=tag(f'{line}_program', f'{U} program (object type)', '', 0, 4, path=f'{p}/program', decimals=0, history=0.5,
                 sim_spec=S('program')),
        step_min=tag(f'{line}_step_min', f'{U} time in phase', 'min', 0, 60, path=f'{p}/phase_time', history=0.5,
                     sim_spec=S('step_min')),
        hold_min=tag(f'{line}_hold_min', f'{U} hold timer (conditions met)', 'min', 0, 60, path=f'{p}/hold_time',
                     history=0.2, sim_spec=S('hold_min')),
        rt=tag(f'{line}_return_tt', f'TT-{i0 + 2} {U} return temperature', '°C', 0, 100, path=f'{p}/return_temperature',
               history=0.2, sim_spec=S('rt', noise=0.15)),
        st=tag(f'{line}_supply_tt', f'TT-{i0 + 1} {U} supply temperature', '°C', 0, 100, path=f'{p}/supply_temperature',
               history=0.2, sim_spec=S('st', noise=0.15)),
        cond=tag(f'{line}_cond', f'CT-{i0 + 3} {U} return conductivity', 'mS/cm', 0, 200, path=f'{p}/conductivity',
                 history=0.3, sim_spec=S('cond', noise=0.2, min=0)),
        conc=tag(f'{line}_conc', f'{U} return concentration', '%', 0, 4, path=f'{p}/concentration', decimals=2,
                 history=0.01, sim_spec=S('conc', noise=0.005, min=0)),
        flow=tag(f'{line}_flow', f'FT-{i0 + 4} {U} supply flow', 'm³/h', 0, 40, path=f'{p}/flow', history=0.2,
                 sim_spec=S('flow', noise=0.2, min=0)),
        pt=tag(f'{line}_supply_pt', f'PT-{i0 + 5} {U} supply pressure', 'bar', 0, 8, path=f'{p}/supply_pressure',
               decimals=2, history=0.05, sim_spec=S('pt', noise=0.03, min=0)),
        sp=tag(f'{line}_sp_run', f'P-{i0 + 1} {U} supply pump running', '', 0, 1, path=f'{p}/supply_pump', bool_=True,
               sim_spec=S('sp')),
        rp=tag(f'{line}_rp_run', f'P-{i0 + 2} {U} return pump running', '', 0, 1, path=f'{p}/return_pump', bool_=True,
               sim_spec=S('rp')),
        route=tag(f'{line}_route', f'V-{i0 + 6} {U} return route', '', 0, 4, path=f'{p}/return_route', decimals=0,
                  history=0.5, sim_spec=S('route')),
        sv=tag(f'{line}_steam_cv', f'E-{i0 + 1} {U} heater steam valve', '%', 0, 100, path=f'{p}/heater_valve',
               decimals=0, history=1.0, sim_spec=S('sv', noise=1.0, min=0, max=100)),
        san_req=tag(f'{line}_san_req', f'{U} program includes sanitise', '', 0, 1, path=f'{p}/sanitise_required',
                    bool_=True, sim_spec=S('san_req')),
        req_t=tag(f'{line}_req_tt', f'{U} required temperature (active phase)', '°C', 0, 100, path=f'{p}/required/temperature',
                  history=0.1, sim_spec=S('req_t')),
        req_c=tag(f'{line}_req_conc', f'{U} required concentration (active phase)', '%', 0, 4, path=f'{p}/required/concentration',
                  decimals=2, history=0.01, sim_spec=S('req_c')),
        req_h=tag(f'{line}_req_hold', f'{U} required hold (active phase)', 'min', 0, 60, path=f'{p}/required/hold',
                  decimals=0, history=0.5, sim_spec=S('req_h')),
        water=tag(f'{line}_water_l', f'{U} water used this run', 'L', 0, 20000, path=f'{p}/water', decimals=0,
                  history=20, sim_spec=S('water', min=0)),
        caustic=tag(f'{line}_caustic_l', f'{U} caustic concentrate this run', 'L', 0, 20, path=f'{p}/caustic_dosed',
                    history=0.1, sim_spec=S('caustic', min=0)),
        acid=tag(f'{line}_acid_l', f'{U} acid concentrate this run', 'L', 0, 20, path=f'{p}/acid_dosed',
                 history=0.1, sim_spec=S('acid', min=0)),
        steam=tag(f'{line}_steam_kg', f'{U} steam this run', 'kg', 0, 1000, path=f'{p}/steam', decimals=0,
                  history=2, sim_spec=S('steam', min=0)),
        recovered=tag(f'{line}_recovered_l', f'{U} returned to the tanks this run', 'L', 0, 10000, path=f'{p}/recovered',
                      decimals=0, history=20, sim_spec=S('recovered', min=0)),
        t_low=tag(f'{line}_t_low', f'{U} temperature not reached', '', 0, 1, path=f'{p}/temperature_low', bool_=True,
                  sim_spec=S('t_low'),
                  alarm={'crit': 1.0,
                         'action': f'{U}: return temperature below the program value, the hold timer has stopped. Check the steam to E-{i0 + 1}, the supply flow and the return pump. The run will be recorded FAILED: repeat the CIP before the object is used.'}),
        c_low=tag(f'{line}_c_low', f'{U} concentration not reached', '', 0, 1, path=f'{p}/concentration_low', bool_=True,
                  sim_spec=S('c_low'),
                  alarm={'crit': 1.0,
                         'action': f'{U}: return concentration below the program value. Check the tank strength (TK-601/602), the dosing pump and for water in the circuit. The run will be recorded FAILED: repeat the CIP before the object is used.'}),
        result=tag(f'{line}_result', f'{U} last run result', '', 0, 3, path=f'{p}/result', decimals=0, sim_spec=S('result'),
                   alarm={'warn': 3.0,
                          'action': f'{U}: the last run failed its checks. The object is not released: repeat the CIP, then sign the record.'}),
    )

# ── Area 700: ammonia refrigeration ──────────────────────────────────────────
# A day of the plant's cooling, worked out here and stored as segments: the
# load follows production, the lead compressor's slide valve follows the
# load, the lag starts above one machine's capacity; a condenser spray pump
# trip ends in a high-pressure cutout, a seal leak sets off the warning stage,
# a chiller-area leak the alarm stage (emergency ventilation), and once a day
# a machine-room release trips the ESD.
A = 'refrigeration'
NH3_A, NH3_B, NH3_C = 4.86886, 1113.928, -10.409      # Antoine, log10(p bar abs), T in K


def p_sat(t_c):
    """Saturation pressure of ammonia (bar gauge) at t_c °C."""
    return 10 ** (NH3_A - NH3_B / (t_c + 273.15 + NH3_C)) - 1.013


def t_sat(p_g):
    return NH3_B / (NH3_A - math.log10(p_g + 1.013)) - NH3_C - 273.15


P_SAT_EXPR = 'pow(10, 4.86886 - 1113.928 / (({t}) + 273.15 - 10.409)) - 1.013'
T_SAT_EXPR = '1113.928 / (4.86886 - log10({p} + 1.013)) + 10.409 - 273.15'
SUCT_SP = DEFAULTS['rf_suct_sp']
CAP_KW = 600.0             # cooling capacity of one compressor at full slide
HP_T0, ESD_T0 = 30000, 75600
LEAK_WARN = [20000, 62000]
LEAK_ALARM = 52000


def in_half(t, a, b):
    x = t % HALF
    return a <= x < b


def ramp(t, a, b, lo, hi, r=300):
    """lo outside [a, b), hi inside, with r-second ramps (half-day time)."""
    x = t % HALF
    if a <= x < b:
        return lo + (hi - lo) * min(1.0, (x - a) / r)
    if b <= x < b + r:
        return hi + (lo - hi) * (x - b) / r
    return lo


def load_kw(t):
    base = 300 + 25 * math.sin(2 * math.pi * (t - 25200) / DAY)
    past = ramp(t, 7200, HALF, 0, 250) + ramp(t, 6600, 7200, 0, 80)
    rx = sum(ramp(t, a, b, 0, 160) for a, b, _ in RX_WINDOWS)
    return base + past + rx


def shape(t, t0, peak, rise, hold, decay):
    """A leak: exponential rise to `peak`, a hold, an exponential decay."""
    x = t - t0
    if x < 0:
        return 0.0
    if x < rise:
        return peak * (1 - math.exp(-3 * x / rise)) / (1 - math.exp(-3))
    if x < rise + hold:
        return peak
    return peak * math.exp(-3 * (x - rise - hold) / decay)


def sensors(t):
    t = t % DAY
    return {
        'at701': 1.0 + shape(t, ESD_T0, 330, 90, 60, 600),
        'at702': 0.8 + sum(shape(t, s, 48, 120, 180, 600) for s in LEAK_WARN),
        'at703': 0.6,
        'at704': 0.7 + shape(t, LEAK_ALARM, 185, 180, 240, 900),
        'at705': 0.5,
    }


def first_cross(f, t0, t1, limit, step=1):
    t = t0
    while t < t1:
        if f(t) >= limit:
            return t
        t += step
    return None


ESD_ON = first_cross(lambda t: sensors(t)['at701'], ESD_T0, ESD_T0 + 400, 300)
ESD_OFF = ESD_ON + 900                       # latched, reset after 15 min
VENT_ALARM_ON = first_cross(lambda t: sensors(t)['at704'], LEAK_ALARM, LEAK_ALARM + 600, 150)
VENT_ALARM_OFF = first_cross(lambda t: -sensors(t)['at704'], LEAK_ALARM + 400, LEAK_ALARM + 5000, -25) + 300


def wet_bulb(t):
    return 24 + 3 * math.cos(2 * math.pi * (t - 25200) / DAY)


def hp_rise(t):
    """Condensing temperature rise (K) after the spray pump trips at HP_T0."""
    x = (t % DAY) - HP_T0
    if x < 0:
        return 0.0
    if x < 900:           # pump off: 7.5 K in 10 minutes, then it levels
        return 7.5 * (1 - math.exp(-3 * x / 600)) / (1 - math.exp(-3))
    if x < 1500:          # pump back: pressure falls
        return 7.5 * math.exp(-3 * (x - 900) / 300)
    return 0.0


def esd(t):
    return ESD_ON <= t % DAY < ESD_OFF


def t_cond(t):
    return wet_bulb(t) + 8.5 + 0.004 * load_kw(t) + hp_rise(t)


HP_CUT = 16.5
C702_CUT = first_cross(lambda t: p_sat(t_cond(t)), HP_T0, HP_T0 + 900, HP_CUT)
C702_BACK = HP_T0 + 1500                     # reset after the pressure is back
assert C702_CUT, 'the spray pump trip must reach the cutout'


def machines(t):
    """Running compressors and their slide valve (%): {name: slide}."""
    td = t % DAY
    if esd(t) or ESD_OFF <= td < ESD_OFF + 120:
        return {}
    avail = ['c701', 'c702']
    if C702_CUT <= td < C702_BACK:
        avail = ['c701'] + (['c703'] if td >= C702_CUT + 60 else [])
    load = load_kw(t)
    if ESD_OFF + 120 <= td < ESD_OFF + 1500:          # pull-down after the ESD
        load += 300 * (1 - (td - ESD_OFF - 120) / 1380)
    n = 1 if load <= 0.9 * CAP_KW else 2
    n = min(n, len(avail))
    slide = max(25.0, min(100.0, load / (n * CAP_KW) * 100))
    return {c: slide for c in avail[:n]}


def suct_dev(t):
    """Saturated suction temperature above the setpoint (K)."""
    td = t % DAY
    m = machines(t)
    cap = sum(m.values()) / 100 * CAP_KW
    dev = 0.15 * math.sin(2 * math.pi * td / 1700)
    if not m:
        x = td - ESD_ON
        return 7.0 * (1 - math.exp(-x / 400))
    if ESD_OFF + 120 <= td < ESD_OFF + 1500:
        x = td - ESD_OFF - 120
        return 7.0 * math.exp(-3 * x / 900) * (1 - math.exp(-(ESD_OFF + 120 - ESD_ON) / 400)) + dev
    if C702_CUT <= td < C702_CUT + 60:
        return 1.2 * (td - C702_CUT) / 60 + dev
    if C702_CUT + 60 <= td < C702_CUT + 300:
        return 1.2 * (1 - (td - C702_CUT - 60) / 240) + dev
    if cap + 1 < load_kw(t):
        return dev + 1.0
    return dev


# Sample times: every 10 minutes, every 30 s around the events, and the
# corners of the load schedule.
_pts = set(range(0, DAY, 600))
for c in (HP_T0, ESD_T0, LEAK_ALARM, *LEAK_WARN):
    _pts.update(range(c - 120, c + 2700, 30))
for h in (0, HALF):
    for a in (6600, 7200, HALF - 1, *[x for w in RX_WINDOWS for x in w[:2]]):
        _pts.update({h + a, h + a + 300})
for x in (C702_CUT, C702_CUT + 60, C702_BACK, ESD_ON, ESD_OFF, ESD_OFF + 120, ESD_OFF + 1500,
          VENT_ALARM_ON, VENT_ALARM_OFF):
    _pts.update({x - 1, x})
PTS = sorted(p for p in _pts if 0 <= p < DAY)


def sampled(f, step_mode=False, tol=0.01, nd=3):
    """Segments through f at the sample times (linear, or held for a bit),
    with straight runs merged."""
    pts = [(t, round(f(t), nd)) for t in PTS] + [(DAY, round(f(0), nd))]
    keep = [pts[0]]
    for i in range(1, len(pts) - 1):
        (t0, v0), (t1, v1), (t2, v2) = keep[-1], pts[i], pts[i + 1]
        if step_mode:
            if v1 != v0:
                keep.append((t1, v1))
            continue
        guess = v0 + (v2 - v0) * (t1 - t0) / (t2 - t0)
        if abs(guess - v1) > tol:
            keep.append((t1, v1))
    keep.append(pts[-1])
    segs = []
    for (t0, v0), (t1, v1) in zip(keep, keep[1:]):
        segs.append([t1 - t0, v0, v0 if step_mode else v1])
    return segs


def ex_segs(segs, fmt, default_of):
    """Segments whose values are recipe expressions: fmt(v) → expression."""
    return [[d, {'expr': fmt(a), 'or': round(default_of(a), 4)}, {'expr': fmt(b), 'or': round(default_of(b), 4)}]
            for d, a, b in segs]


def suct_pressure_segs(dev_fn):
    segs = sampled(dev_fn, tol=0.05)
    return ex_segs(segs, lambda v: P_SAT_EXPR.format(t='{internal/rf_suct_sp} + ' + repr(v)),
                   lambda v: p_sat(SUCT_SP + v))


def calc(expr, default):
    """A value the PLC computes from other tags of this device (a binding)."""
    return const({'expr': expr, 'or': round(default, 4)})


RF_INT = dict(
    suct_sp=internal('rf_suct_sp', 'Saturated suction temperature setpoint', '°C', -20, 0, path=f'{A}/pic710/sp_temperature',
                     base=SUCT_SP),
)
COMP = {}
HOURS0 = {'c701': 21840, 'c702': 14210, 'c703': 6390}
for k, c in enumerate(['c701', 'c702', 'c703']):
    name = f'C-70{k + 1}'
    p = f'{A}/{c}'

    def run_f(t, c=c):
        return 1.0 if c in machines(t) else 0.0

    def slide_f(t, c=c):
        return machines(t).get(c, 0.0)

    def kw_f(t, c=c):
        s = machines(t).get(c)
        return 0.0 if s is None else 28 + 1.55 * s * (1 + 0.012 * (t_cond(t) - 35))

    def since_stop(t, c=c):
        for back in range(0, 3600, 30):
            if c in machines(t - back):
                return back
        return 3600

    def disc_f(t, c=c):
        s = machines(t).get(c)
        hot = 70 + 0.06 * (s or 60) + 1.2 * hp_rise(t)
        if s is not None:
            return hot
        b = since_stop(t)
        return 32 + (hot - 32) * math.exp(-b / 900) if b < 3600 else 32.0

    def oil_f(t, c=c):
        s = machines(t).get(c)
        if s is not None:
            return 49 + 0.03 * s + 0.4 * hp_rise(t)
        b = since_stop(t)
        return 30 + 20 * math.exp(-b / 1200) if b < 3600 else 30.0

    def oil_dp_f(t, c=c):
        return 2.3 if c in machines(t) else 0.0

    COMP[c] = dict(
        name=name,
        run=tag(f'{c}_run', f'{name} running', '', 0, 1, path=f'{p}/run', bool_=True,
                sim_spec=seq(sampled(run_f, step_mode=True))),
        slide=tag(f'{c}_slide', f'{name} slide valve (capacity)', '%', 0, 100, path=f'{p}/slide_valve', decimals=0,
                  history=1.0, sim_spec=seq(sampled(slide_f, tol=1.0, nd=1), noise=0.4, min=0, max=100)),
        kw=tag(f'{c}_kw', f'{name} motor power', 'kW', 0, 250, path=f'{p}/power', decimals=0, history=2.0,
               sim_spec=seq(sampled(kw_f, tol=1.5, nd=1), noise=0.8, min=0)),
        suct=tag(f'{c}_suct_pt', f'{name} suction pressure', 'bar', -1, 10, path=f'{p}/suction_pressure', decimals=2,
                 history=0.03, sim_spec=calc(f'{{food/rf_suct_pt}} + {0.03 * (k + 1):.2f}', p_sat(SUCT_SP) + 0.03 * (k + 1))),
        disc=tag(f'{c}_disc_pt', f'{name} discharge pressure', 'bar', 0, 25, path=f'{p}/discharge_pressure', decimals=2,
                 history=0.05, sim_spec=seq(sampled(lambda t: p_sat(t_cond(t)) + 0.15, tol=0.05, nd=2), noise=0.02)),
        disc_tt=tag(f'{c}_disc_tt', f'{name} discharge temperature', '°C', 0, 150, path=f'{p}/discharge_temperature',
                    history=0.3, sim_spec=seq(sampled(disc_f, tol=0.5, nd=1), noise=0.2),
                    alarm={'warn': 90.0, 'crit': 100.0, 'deadband': 1.0,
                           'action': f'{name} discharge too hot: check the oil injection and the oil cooler; unload the compressor.'}),
        oil_tt=tag(f'{c}_oil_tt', f'{name} oil temperature', '°C', 0, 100, path=f'{p}/oil_temperature', history=0.3,
                   sim_spec=seq(sampled(oil_f, tol=0.5, nd=1), noise=0.15),
                   alarm={'warn': 60.0, 'crit': 65.0, 'deadband': 0.5,
                          'action': f'{name} oil too hot: check the oil cooler (thermosyphon or water) and its valve.'}),
        oil_dp=tag(f'{c}_oil_dp', f'{name} oil pressure differential', 'bar', 0, 6, path=f'{p}/oil_pressure_diff',
                   decimals=2, history=0.05, sim_spec=seq(sampled(oil_dp_f, step_mode=True), noise=0.03, min=0)),
        hp=tag(f'{c}_hp_cut', f'{name} high-pressure cutout', '', 0, 1, path=f'{p}/hp_cutout', bool_=True,
               sim_spec=seq(sampled(lambda t, k=k: 1.0 if k == 1 and C702_CUT <= t % DAY < C702_BACK else 0.0,
                                    step_mode=True)),
               alarm={'crit': 1.0,
                      'action': f'{name} stopped on high discharge pressure. Check the evaporative condenser (spray pump, fans, non-condensables) before resetting the cutout.'}),
        hours=tag(f'{c}_hours', f'{name} run hours', 'h', 0, 1e6, path=f'{p}/run_hours', decimals=0,
                  sim_spec=counter([0.97, 0.42, 0.04][k], HOURS0[c])),
        mode=internal(f'{c}_mode', f'{name} mode (0 auto, 1 manual)', '', 0, 1, path=f'{p}/mode', decimals=0),
    )

RF = dict(
    suct_pt=tag('rf_suct_pt', 'PT-710 suction header pressure', 'bar', -1, 10, path=f'{A}/pt710/pressure', decimals=2,
                history=0.02, sim_spec=seq(suct_pressure_segs(suct_dev), noise=0.01)),
    suct_sp_pt=tag('rf_suct_sp_pt', 'PIC-710 suction pressure setpoint (from the temperature)', 'bar', -1, 10,
                   path=f'{A}/pic710/sp_pressure', decimals=2,
                   sim_spec=const({'expr': P_SAT_EXPR.format(t='{internal/rf_suct_sp}'), 'or': round(p_sat(SUCT_SP), 4)})),
    suct_tt=tag('rf_suct_tsat', 'TS-710 saturated suction temperature', '°C', -50, 30, path=f'{A}/pt710/saturation',
                history=0.05, sim_spec=calc(T_SAT_EXPR.format(p='{food/rf_suct_pt}'), SUCT_SP),
                alarm={'warn': -3.0, 'crit': 0.0, 'deadband': 0.3, 'on_delay_secs': 60,
                       'action': 'Suction temperature high: the compressors cannot hold the load, ice water will warm. Check that the lead and lag compressors run and load.'}),
    disc_pt=tag('rf_disc_pt', 'PT-720 discharge header pressure', 'bar', 0, 25, path=f'{A}/pt720/pressure', decimals=2,
                history=0.03, sim_spec=seq(sampled(lambda t: p_sat(t_cond(t)), tol=0.05, nd=2), noise=0.02),
                alarm={'warn': 15.0, 'crit': HP_CUT, 'deadband': 0.2,
                       'action': 'High condensing pressure: check the evaporative condenser spray pump and fans, and purge non-condensables. Compressors cut out at 16.5 bar.'}),
    disc_tt=tag('rf_disc_tsat', 'TS-720 saturated condensing temperature', '°C', -10, 60, path=f'{A}/pt720/saturation',
                history=0.05, sim_spec=calc(T_SAT_EXPR.format(p='{food/rf_disc_pt}'), t_cond(0))),
    wb=tag('ec720_wb', 'EC-720 ambient wet bulb', '°C', 0, 40, path=f'{A}/ec720/wet_bulb', history=0.1,
           sim_spec=seq(sampled(wet_bulb, tol=0.1, nd=2), noise=0.05)),
    fan=tag('ec720_fan', 'EC-720 condenser fan speed', '%', 0, 100, path=f'{A}/ec720/fan_speed', decimals=0, history=1,
            sim_spec=seq(sampled(lambda t: min(100.0, 30 + 0.07 * load_kw(t) + 20 * hp_rise(t)), tol=1, nd=0),
                         noise=0.5, min=0, max=100)),
    spray=tag('p722_run', 'P-722 condenser spray pump running', '', 0, 1, path=f'{A}/p722/run', bool_=True,
              sim_spec=seq(sampled(lambda t: 0.0 if HP_T0 <= t % DAY < HP_T0 + 900 else 1.0, step_mode=True))),
    spray_trip=tag('p722_trip', 'P-722 condenser spray pump trip', '', 0, 1, path=f'{A}/p722/trip', bool_=True,
                   sim_spec=seq(sampled(lambda t: 1.0 if HP_T0 <= t % DAY < HP_T0 + 900 else 0.0, step_mode=True)),
                   alarm={'crit': 1.0,
                          'action': 'Condenser spray pump tripped: condensing pressure will climb to the cutout. Reset or start the spare pump, check the basin level.'}),
    hpr=tag('hpr730_lt', 'HPR-730 high-pressure receiver level', '%', 0, 100, path=f'{A}/hpr730/level', decimals=0,
            history=0.5, sim_spec=seq(sampled(lambda t: 46 + 14 * (1 if esd(t) else 0) - 4 * hp_rise(t) / 7.5, tol=0.5, nd=1),
                                      noise=0.3),
            alarm={'warn': 85.0, 'low_warn': 15.0, 'deadband': 1.0,
                   'action': 'Receiver level off: low means a refrigerant shortage or a leak (check the detectors); high means liquid backing up in the condenser.'}),
    lpr=tag('lpr740_lt', 'LPR-740 low-pressure recirculator level', '%', 0, 100, path=f'{A}/lpr740/level', decimals=0,
            history=0.5,
            sim_spec=seq(sampled(lambda t: 38 + (24 * math.exp(-max(0, t % DAY - ESD_OFF - 120) / 600)
                                                 if ESD_OFF + 120 <= t % DAY < ESD_OFF + 3000 else 0), tol=0.5, nd=1),
                         noise=0.4),
            alarm={'warn': 60.0, 'crit': 70.0, 'low_warn': 20.0, 'deadband': 1.0,
                   'action': 'Recirculator level high: liquid can carry over to the compressors. Check the liquid feed valve; the compressors stop at the high-high level.'}),
    p741a=tag('p741a_run', 'P-741A ammonia pump running', '', 0, 1, path=f'{A}/p741a/run', bool_=True,
              sim_spec=seq(sampled(lambda t: 0.0 if esd(t) else 1.0, step_mode=True))),
    p741b=tag('p741b_run', 'P-741B ammonia pump (standby) running', '', 0, 1, path=f'{A}/p741b/run', bool_=True,
              sim_spec=const(0)),
    p741_dp=tag('p741_dp', 'P-741 pump differential pressure', 'bar', 0, 6, path=f'{A}/p741/dp', decimals=2, history=0.05,
                sim_spec=seq(sampled(lambda t: 0.0 if esd(t) else 1.7, step_mode=True), noise=0.03, min=0)),
    iw_sup=tag('iw750_supply_tt', 'TT-751 ice water supply (E-750)', '°C', -5, 20, path=f'{A}/e750/supply', history=0.05,
               sim_spec=seq(sampled(lambda t: 1.0 + 0.0012 * (load_kw(t) - 450) + 0.6 * max(0.0, suct_dev(t) - 0.3),
                                    tol=0.05, nd=2), noise=0.03),
               alarm={'warn': 3.0, 'crit': 4.5, 'deadband': 0.1, 'on_delay_secs': 30,
                      'action': 'Ice water warm: pasteurised product and raw milk leave warmer. Check the compressors and the ice-water pumps; slow the pasteuriser if product leaves above 6 °C.'}),
    iw_ret=tag('iw750_return_tt', 'TT-752 ice water return', '°C', -5, 25, path=f'{A}/e750/return', history=0.05,
               sim_spec=seq(sampled(lambda t: 5.5 + 0.004 * (load_kw(t) - 450) + 0.6 * max(0.0, suct_dev(t) - 0.3),
                                    tol=0.05, nd=2), noise=0.03)),
    iw_kw=tag('iw750_kw', 'E-750 ice-water duty', 'kW', 0, 1500, path=f'{A}/e750/duty', decimals=0, history=3,
              sim_spec=seq(sampled(lambda t: 0.62 * load_kw(t), tol=3, nd=0), noise=2)),
    gl_sup=tag('gl760_supply_tt', 'TT-761 glycol supply (E-760)', '°C', -15, 15, path=f'{A}/e760/supply', history=0.05,
               sim_spec=seq(sampled(lambda t: -4.0 + 0.8 * max(0.0, suct_dev(t) - 0.3), tol=0.05, nd=2), noise=0.03),
               alarm={'warn': -1.0, 'crit': 1.0, 'deadband': 0.1, 'on_delay_secs': 30,
                      'action': 'Glycol warm: silo and buffer tank jackets lose cooling. Check the compressors and the glycol pump.'}),
    gl_ret=tag('gl760_return_tt', 'TT-762 glycol return', '°C', -15, 20, path=f'{A}/e760/return', history=0.05,
               sim_spec=seq(sampled(lambda t: -0.5 + 0.8 * max(0.0, suct_dev(t) - 0.3), tol=0.05, nd=2), noise=0.03)),
    gl_kw=tag('gl760_kw', 'E-760 glycol duty', 'kW', 0, 1000, path=f'{A}/e760/duty', decimals=0, history=3,
              sim_spec=seq(sampled(lambda t: 0.38 * load_kw(t), tol=3, nd=0), noise=2)),
    load=tag('rf_load_kw', 'Refrigeration load (cooling delivered)', 'kW', 0, 2000, path=f'{A}/load', decimals=0,
             history=3, sim_spec=seq(sampled(lambda t: load_kw(t) if machines(t) else 0.0, tol=3, nd=0), noise=3, min=0)),
    kw=tag('rf_kw', 'Refrigeration electrical power', 'kW', 0, 800, path=f'{A}/power', decimals=0, history=2,
           sim_spec=seq(sampled(lambda t: sum(28 + 1.55 * s * (1 + 0.012 * (t_cond(t) - 35)) for s in machines(t).values())
                                + 14 + 0.25 * min(100.0, 30 + 0.07 * load_kw(t)) + (0 if esd(t) else 7.5), tol=1.5, nd=1),
                        noise=1.0, min=0)),
    cop=tag('rf_cop', 'Refrigeration COP (estimate)', '', 0, 10, path=f'{A}/cop', decimals=2,
            sim_spec=calc('if({food/rf_kw} > 30, {food/rf_load_kw} / max({food/rf_kw}, 1), 0)', 3.0)),
    kwh=tag('rf_kwh', 'EM-790 refrigeration energy meter', 'kWh', 0, 1e9, path=f'{A}/em790/meter', decimals=0,
            history=1.0, sim_spec=counter(205, 1_284_000), cfg={'report': {'daily': 'delta', 'label': 'Refrigeration electricity'}}),
    on=tag('rf_on', 'Refrigeration plant running', '', 0, 1, path=f'{A}/running', bool_=True,
           sim_spec=seq(sampled(lambda t: 1.0 if machines(t) else 0.0, step_mode=True))),
)

# Ammonia detection: five fixed sensors, warning 25 ppm, alarm 150 ppm
# (emergency ventilation), ESD 300 ppm (compressors and ammonia pumps stop,
# machine room ventilation, the ESD latches until reset).
NH3_SENSORS = [('at701', 'AT-701 machine room, compressors'), ('at702', 'AT-702 machine room, HP receiver'),
               ('at703', 'AT-703 pump room, LPR-740'), ('at704', 'AT-704 process chillers E-750/E-760'),
               ('at705', 'AT-705 roof, evaporative condenser')]
NH3_WARN, NH3_ALARM, NH3_ESD = 25.0, 150.0, 300.0
NH3 = {}
for k, label in NH3_SENSORS:
    NH3[k] = tag(f'{k}_ppm', f'{label}', 'ppm', 0, 1000, path=f'{A}/nh3/{k}', decimals=0, history=1,
                 sim_spec=seq(sampled(lambda t, k=k: sensors(t)[k], tol=1.0, nd=1), noise=0.3, min=0),
                 alarm={'warn': NH3_WARN, 'crit': NH3_ALARM, 'deadband': 2.0,
                        'action': f'Ammonia at {label.split(" ", 1)[0]}: warning at 25 ppm, check the area with a hand-held detector and breathing protection; at 150 ppm the emergency ventilation starts: evacuate the area and call the refrigeration technician.'})


def nh3_max(t):
    return max(sensors(t).values())


def vent(t):
    """Emergency ventilation: on at 150 ppm (or the ESD), off 5 minutes after
    every sensor reads below 25 ppm again."""
    if esd(t) or nh3_max(t) >= NH3_ALARM:
        return True
    stretch = 0      # seconds below 25 ppm, going back from t
    for back in range(0, 7200, 10):
        x = t - back
        if esd(x) or nh3_max(x) >= NH3_ALARM:
            return True
        if nh3_max(x) < NH3_WARN:
            stretch += 10
            if stretch >= 300:
                return False
        else:
            stretch = 0
    return False


def stage(t):
    if esd(t):
        return 3
    m = nh3_max(t)
    return 2 if m >= NH3_ALARM else (1 if m >= NH3_WARN else 0)


NH3S = dict(
    max=tag('nh3_max_ppm', 'Ammonia, highest sensor', 'ppm', 0, 1000, path=f'{A}/nh3/highest', decimals=0, history=1,
            sim_spec=seq(sampled(nh3_max, tol=1.0, nd=1), noise=0.3, min=0)),
    stage=tag('nh3_stage', 'Ammonia detection stage', '', 0, 3, path=f'{A}/nh3/stage', decimals=0,
              sim_spec=seq(sampled(stage, step_mode=True))),
    vent=tag('ef780_run', 'EF-780 emergency ventilation running', '', 0, 1, path=f'{A}/ef780/run', bool_=True,
             sim_spec=seq(sampled(lambda t: 1.0 if vent(t) else 0.0, step_mode=True))),
    esd=tag('nh3_esd', 'Ammonia emergency shutdown (ESD)', '', 0, 1, path=f'{A}/nh3/esd', bool_=True,
            sim_spec=seq(sampled(lambda t: 1.0 if esd(t) else 0.0, step_mode=True)),
            alarm={'crit': 1.0,
                   'action': 'AMMONIA ESD: 300 ppm reached. Compressors and ammonia pumps are stopped, the machine room is ventilated. Evacuate, call the emergency team; reset only after the leak is found and isolated and every sensor reads below 25 ppm.'}),
    reset=internal('nh3_esd_reset', 'Ammonia ESD reset request', '', 0, 1, path=f'{A}/nh3/esd_reset', decimals=0),
)

# ── Area 900: utilities ──────────────────────────────────────────────────────
A = 'utilities'
UT = dict(
    steam_pt=tag('b901_pt', 'B-901 steam header pressure', 'bar', 0, 16, path=f'{A}/b901/pressure', history=0.05,
                 sim_spec=sine(8.0, 0.2, 900, noise=0.03),
                 alarm={'low_warn': 6.5, 'low_crit': 5.5, 'deadband': 0.1,
                        'action': 'Steam pressure low: the pasteuriser hot-water set and the CIP heaters lose heat. Check the boiler.'}),
    steam_tph=tag('b901_tph', 'B-901 steam flow', 't/h', 0, 6, path=f'{A}/b901/flow', decimals=2, history=0.02,
                  sim_spec=sine(1.6, 0.25, 2400, noise=0.03)),
    steam_t=tag('b901_meter', 'B-901 steam meter', 't', 0, 1e9, path=f'{A}/b901/meter', decimals=0, history=1.0,
                sim_spec=counter(1.6, 52_300), cfg={'report': {'daily': 'delta', 'label': 'Steam'}}),
    water=tag('fm902_meter', 'FM-902 process water meter', 'm³', 0, 1e9, path=f'{A}/fm902/meter', decimals=0,
              history=1.0, sim_spec=counter(14, 186_400), cfg={'report': {'daily': 'delta', 'label': 'Process water'}}),
    air=tag('ac903_pt', 'AC-903 compressed air header', 'bar', 0, 10, path=f'{A}/ac903/pressure', decimals=2,
            history=0.05, sim_spec=sine(6.9, 0.15, 600, noise=0.02),
            alarm={'low_warn': 5.8, 'low_crit': 5.0, 'deadband': 0.1,
                   'action': 'Instrument air low: valves (including the divert valve) go to their safe position. Check the compressor.'}),
    kw=tag('em901_kw', 'EM-901 plant power', 'kW', 0, 3000, path=f'{A}/em901/power', decimals=0, history=3,
           sim_spec=sine(720, 60, 3600, noise=5)),
    kwh=tag('em901_kwh', 'EM-901 plant energy meter', 'kWh', 0, 1e9, path=f'{A}/em901/meter', decimals=0, history=1.0,
            sim_spec=counter(720, 2_610_000), cfg={'report': {'daily': 'delta', 'label': 'Plant electricity'}}),
)

# ── production definitions (Integrator shift and daily reports) ─────────────
SHIFTS = [{'name': 'Shift 1', 'start': '06:00'}, {'name': 'Shift 2', 'start': '14:00'},
          {'name': 'Shift 3', 'start': '22:00'}]
PROCESS_LINE = {
    'line': 'Process line', 'kind': 'liquid_food', 'shifts': SHIFTS, 'running': ref('ps301_on'),
    'values': [
        {'id': 'received', 'name': 'Raw milk received', 'tag': ref('ft101_flow'), 'agg': 'integral', 'unit': 'm³', 'decimals': 1},
        {'id': 'pasteurised', 'name': 'Pasteurised to buffer', 'tag': ref('ps301_fwd_flow'), 'agg': 'integral', 'unit': 'm³',
         'decimals': 1},
        {'id': 'diverted', 'name': 'Diverted to balance tank', 'tag': ref('ps301_div_flow'), 'agg': 'integral', 'unit': 'm³',
         'decimals': 2},
        {'id': 'divert_min', 'name': 'Time diverted', 'tag': ref('fdv301_pos'), 'agg': 'time_above', 'limit': 0.5,
         'unit': 'min', 'decimals': 1},
        {'id': 'diverts', 'name': 'Diverts', 'tag': ref('fdv301_pos'), 'agg': 'count_above', 'limit': 0.5, 'unit': '',
         'decimals': 0},
        {'id': 'filled', 'name': 'Product filled', 'tag': ref('f501_flow'), 'agg': 'integral', 'unit': 'm³', 'decimals': 1},
        {'id': 'hold_min', 'name': 'Holding tube, lowest', 'tag': ref('tt304_tt'), 'agg': 'min', 'unit': '°C', 'decimals': 1},
        {'id': 'out_max', 'name': 'Product out, warmest', 'tag': ref('tt307_tt'), 'agg': 'max', 'unit': '°C', 'decimals': 1},
        {'id': 'steam', 'name': 'Pasteuriser steam', 'tag': ref('ps301_steam_kgh'), 'agg': 'integral', 'unit': 'kg', 'decimals': 0},
    ],
    'derived': [
        {'name': 'Divert share', 'op': 'ratio', 'of': ['diverted', 'pasteurised'], 'scale': 100, 'unit': '%', 'decimals': 2},
        {'name': 'Filled of pasteurised', 'op': 'ratio', 'of': ['filled', 'pasteurised'], 'scale': 100, 'unit': '%',
         'decimals': 1},
        {'name': 'Steam per m³', 'op': 'ratio', 'of': ['steam', 'pasteurised'], 'unit': 'kg/m³', 'decimals': 1},
    ],
}
REFRIGERATION = {
    'line': 'Ammonia refrigeration', 'kind': 'refrigeration', 'shifts': SHIFTS, 'running': ref('rf_on'),
    'values': [
        *[{'id': f'{c}_h', 'name': f'{COMP[c]["name"]} run hours', 'tag': ref(f'{c}_run'), 'agg': 'time_above', 'limit': 0.5,
           'scale': 1 / 60, 'unit': 'h', 'decimals': 1} for c in COMP],
        *[{'id': f'{c}_starts', 'name': f'{COMP[c]["name"]} starts', 'tag': ref(f'{c}_run'), 'agg': 'count_above',
           'limit': 0.5, 'unit': '', 'decimals': 0} for c in COMP],
        {'id': 'energy', 'name': 'Electricity', 'tag': ref('rf_kw'), 'agg': 'integral', 'unit': 'kWh', 'decimals': 0},
        {'id': 'cooling', 'name': 'Cooling delivered', 'tag': ref('rf_load_kw'), 'agg': 'integral', 'unit': 'kWh', 'decimals': 0},
        {'id': 'tsuct', 'name': 'Saturated suction, average', 'tag': ref('rf_suct_tsat'), 'agg': 'avg', 'unit': '°C', 'decimals': 1},
        {'id': 'tcond', 'name': 'Saturated condensing, average', 'tag': ref('rf_disc_tsat'), 'agg': 'avg', 'unit': '°C',
         'decimals': 1},
        {'id': 'pdisc_max', 'name': 'Discharge pressure, highest', 'tag': ref('rf_disc_pt'), 'agg': 'max', 'unit': 'bar',
         'decimals': 2},
        {'id': 'hp_cut', 'name': 'High-pressure cutouts', 'tag': ref('c702_hp_cut'), 'agg': 'count_above', 'limit': 0.5,
         'unit': '', 'decimals': 0},
        {'id': 'iw', 'name': 'Ice water supply, average', 'tag': ref('iw750_supply_tt'), 'agg': 'avg', 'unit': '°C', 'decimals': 2},
        {'id': 'nh3_warn', 'name': 'Ammonia warnings (25 ppm)', 'tag': ref('nh3_max_ppm'), 'agg': 'count_above',
         'limit': NH3_WARN, 'unit': '', 'decimals': 0},
        {'id': 'nh3_alarm', 'name': 'Ammonia alarms (150 ppm)', 'tag': ref('nh3_max_ppm'), 'agg': 'count_above',
         'limit': NH3_ALARM, 'unit': '', 'decimals': 0},
        {'id': 'nh3_esd', 'name': 'Ammonia ESD trips', 'tag': ref('nh3_esd'), 'agg': 'count_above', 'limit': 0.5, 'unit': '',
         'decimals': 0},
        {'id': 'nh3_min', 'name': 'Time above 25 ppm', 'tag': ref('nh3_max_ppm'), 'agg': 'time_above', 'limit': NH3_WARN,
         'unit': 'min', 'decimals': 0},
        {'id': 'nh3_peak', 'name': 'Ammonia, highest', 'tag': ref('nh3_max_ppm'), 'agg': 'max', 'unit': 'ppm', 'decimals': 0},
    ],
    'derived': [
        {'name': 'COP (cooling / electricity)', 'op': 'ratio', 'of': ['cooling', 'energy'], 'unit': '', 'decimals': 2},
    ],
}
# the line definitions sit on their running tags
for t in tags:
    if t['key'] == 'ps301_on':
        t.setdefault('source_config', {})['production'] = PROCESS_LINE
    if t['key'] == 'rf_on':
        t.setdefault('source_config', {})['production'] = REFRIGERATION

# ── recipe tags (internal) ────────────────────────────────────────────────────
A = 'recipe'
RCP = dict(
    flow=internal('rcp_flow', 'Recipe: pasteuriser flow', 'm³/h', 4, 15, path=f'{A}/flow', decimals=1),
    hold_temp=internal('rcp_hold_temp', 'Recipe: holding temperature', '°C', 70, 95, path=f'{A}/hold_temperature'),
    hold_limit=internal('rcp_hold_limit', 'Recipe: legal divert limit', '°C', 70, 95, path=f'{A}/divert_limit'),
    hold_s=internal('rcp_hold_s', 'Recipe: holding time', 's', 10, 60, path=f'{A}/holding_time', decimals=0),
    base=internal('rcp_base_l', 'Recipe: base liquid per batch', 'L', 2000, 9000, path=f'{A}/base', decimals=0),
    sugar=internal('rcp_sugar_kg', 'Recipe: sugar per batch', 'kg', 0, 900, path=f'{A}/sugar', decimals=0),
    flavour=internal('rcp_flavour_kg', 'Recipe: flavour / concentrate per batch', 'kg', 0, 500, path=f'{A}/flavour', decimals=0),
    stab=internal('rcp_stab_kg', 'Recipe: stabiliser per batch', 'kg', 0, 40, path=f'{A}/stabiliser', decimals=1),
    fill_temp=internal('rcp_fill_temp', 'Recipe: product temperature out', '°C', 1, 10, path=f'{A}/fill_temperature'),
    number=internal('rcp_number', 'Product recipe in use', '', 0, 99, path=f'{A}/number', decimals=0),
)
CIPP = {}
for k, label, ct, cc, ch, at, ac, ah, st, sh in CIP_TYPES:
    cm, am, sm = HOLD_MAX[k]
    p = f'cip_program/{k}'
    CIPP[k] = dict(
        ct=internal(f'cip_{k}_ct', f'CIP {label}: caustic temperature', '°C', 50, 95, path=f'{p}/caustic_temperature'),
        cc=internal(f'cip_{k}_cc', f'CIP {label}: caustic concentration', '%', 0.5, 4, path=f'{p}/caustic_concentration',
                    decimals=2),
        ch=internal(f'cip_{k}_ch', f'CIP {label}: caustic hold', 'min', 1, cm, path=f'{p}/caustic_hold', decimals=0),
        at=internal(f'cip_{k}_at', f'CIP {label}: acid temperature', '°C', 40, 90, path=f'{p}/acid_temperature'),
        ac=internal(f'cip_{k}_ac', f'CIP {label}: acid concentration', '%', 0.3, 3, path=f'{p}/acid_concentration',
                    decimals=2),
        ah=internal(f'cip_{k}_ah', f'CIP {label}: acid hold', 'min', 1, am, path=f'{p}/acid_hold', decimals=0),
    )
    if st is not None:
        CIPP[k]['st'] = internal(f'cip_{k}_st', f'CIP {label}: sanitise temperature', '°C', 70, 95,
                                 path=f'{p}/sanitise_temperature')
        CIPP[k]['sh'] = internal(f'cip_{k}_sh', f'CIP {label}: sanitise hold', 'min', 1, sm, path=f'{p}/sanitise_hold',
                                 decimals=0)
CIPP['front'] = internal('cip_front_ms', 'CIP: chemical front at the return (conductivity)', 'mS/cm', 5, 60,
                         path='cip_program/front_conductivity')
CIPP['rinse'] = internal('cip_rinse_ms', 'CIP: rinse clean below (conductivity)', 'mS/cm', 0.2, 5,
                         path='cip_program/rinse_conductivity', decimals=2)
CIPP['number'] = internal('cip_program_set', 'CIP program set in use', '', 0, 99, path='cip_program/number', decimals=0)


# ── screens ─────────────────────────────────────────────────────────────────

def expr(e):
    return {'kind': 'expr', 'expr': e}


def mp(e, cases, other):
    return {'kind': 'map', 'expr': e, 'cases': cases, 'else': other}


def bind(r):
    return {'kind': 'tag', 'tag': r}


def v(r):
    return '{' + r + '}'


class Screen:
    count = 0

    def __init__(self, sid, name, *, kind='replace', w=1920, h=1080, x=0, y=0, title=None, modal=False,
                 background=STAGE, sim=False):
        self.id, self.name = sid, name
        self.rows, self.z, self.refs = [], 0, []
        self.sim = sim
        Screen.count += 1
        self.order = Screen.count
        cfg = {'kind': kind, 'background': background}
        if title:
            cfg['title'] = title
        if kind == 'popup':
            cfg['modal'] = modal
            cfg['closeOnOutside'] = not modal
        self.add('__screen', 'screen', x, y, w, h, **cfg)

    def add(self, pid, ty, x, y, w, h, sensors=None, **config):
        assert not any(r['equipment_id'] == pid for r in self.rows), f'{self.id}: duplicate part {pid}'
        cfg = {k: val for k, val in config.items() if val is not None}
        if ty == 'text' and 'color' not in cfg:
            cfg['color'] = INK
        cfg['z'] = self.z
        self.z += 1
        row = {'equipment_id': pid, 'equipment_type': ty, 'x': round(x, 1), 'y': round(y, 1),
               'width': round(w, 1), 'height': round(h, 1), 'config': cfg}
        if sensors:
            row['sensors'] = sensors
            self.refs.extend(sensors)
        # Tags named by bindings and actions are members of the screen too, so
        # its tag list, cards view and history show them.
        self.refs.extend(re.findall(rf'(?:{DEV}|internal)/[a-z0-9_]+', json.dumps(cfg)))
        self.rows.append(row)
        return row

    def text(self, pid, x, y, w, h, text, size=14, **kw):
        return self.add(pid, 'text', x, y, w, h, text=text, fontSize=size, **kw)

    def value(self, pid, x, y, w, h, r, fmt, size=15, **kw):
        kw.setdefault('fontFamily', 'monospace')
        b = kw.pop('bindings', {})
        b['value'] = bind(r)
        return self.add(pid, 'text', x, y, w, h, text='—', value='', format=fmt, fontSize=size, bindings=b, **kw)

    def rect(self, pid, x, y, w, h, fill=PANEL, stroke=PANEL_LINE, sw=1, radius=6, **kw):
        return self.add(pid, 'shape', x, y, w, h, shape='round_rect' if radius else 'rect', radius=radius or None,
                        fill=fill, stroke=stroke, strokeWidth=sw, **kw)

    def line(self, pid, pts, color=PIPE, sw=6, **kw):
        """A pipe or line through absolute points."""
        xs = [p[0] for p in pts]
        ys = [p[1] for p in pts]
        bx = min(xs) - sw / 2
        by = min(ys) - sw / 2
        w = max(xs) - min(xs) + sw
        h = max(ys) - min(ys) + sw
        rel = [[round(px - bx, 1), round(py - by, 1)] for px, py in zip(xs, ys)]
        return self.add(pid, 'shape', bx, by, w, h, shape='polyline', points=rel, stroke=color, strokeWidth=sw,
                        fill='none', **kw)

    def flow(self, pid, pts, run_expr, color=PRODUCT, sw=6):
        """A pipe with a dashed product line on top while `run_expr` holds."""
        self.line(pid, pts, sw=sw)
        self.line(f'{pid}_f', pts, color=color, sw=max(2, sw // 2), dash='dash',
                  bindings={'visible': expr(run_expr)})

    def button(self, pid, x, y, w, h, label, actions, active=False, size=14, **kw):
        g = f'g_{pid}'
        self.rect(f'{pid}_b', x, y, w, h, fill=DARK if active else '#ffffff', stroke=STROKE, sw=1, radius=5, group=g,
                  label=label, actions=actions, **kw)
        self.text(f'{pid}_t', x, y, w, h, label, size, align='center', fontWeight='bold',
                  color='#ffffff' if active else INK, group=g)

    def rows_of(self, pid, x, y, w, items, size=15, step=30, label_w=None, vsize=None):
        """Label/value rows: items are (label, ref, format[, alarm_at])."""
        label_w = label_w or int(w * 0.58)
        for j, it in enumerate(items):
            lab, r, fmt = it[:3]
            hi = it[3] if len(it) > 3 else None
            yy = y + j * step
            self.text(f'{pid}{j}_l', x, yy, label_w, step - 4, lab, size, color=MUTED)
            if fmt == 'RUN':
                self.text(f'{pid}{j}_v', x + label_w, yy, w - label_w, step - 4, 'STOPPED', vsize or size + 2,
                          align='right', fontWeight='bold',
                          bindings={'text': mp(v(r), [{'op': '>=', 'v': 1, 'out': 'RUNNING'}], 'STOPPED')})
                continue
            b = {'color': mp(v(r), [{'op': '>=', 'v': hi, 'out': ALARM}], INK)} if hi is not None else {}
            self.value(f'{pid}{j}_v', x + label_w, yy, w - label_w, step - 4, r, fmt, vsize or size + 2, align='right',
                       bindings=b)

    def doc(self):
        refs = []
        for r in self.refs:
            if r not in refs:
                refs.append(r)
        d = {'id': self.id, 'name': self.name, 'sort_order': self.order}
        if self.sim:
            d['simulation_mode'] = True
            d['sim_profile'] = SIM
        if refs:
            d['tags'] = [{'ref': r, 'sort_order': i} for i, r in enumerate(refs)]
        d['scada'] = {'equipment': self.rows}
        return d


SCENE = 'food_3d'
# Where each 2D screen sits in the 3D screen ('' = the whole plant).
AREA_3D = {DEV: '', 'receiving': 'receiving', 'mixing': 'mixing', 'pasteuriser': 'pasteuriser', 'filling': 'filling',
           'cip': 'cip', 'refrigeration': 'refrigeration', 'nh3': 'refrigeration', 'alarms_trends': ''}

NAV = [(DEV, 'Overview'), ('receiving', 'Receiving'), ('mixing', 'Mixing'), ('pasteuriser', 'Pasteuriser'),
       ('filling', 'Filling'), ('cip', 'CIP'), ('refrigeration', 'Refrigeration'), ('nh3', 'NH3 safety'),
       ('alarms_trends', 'Alarms')]


def header(s, title):
    s.rect('hdr', 0, 0, 1920, 64, fill='#cfd3d8', stroke='none', sw=0, radius=0)
    s.text('hdr_plant', 24, 6, 400, 30, 'Liquid-food plant · Line 1', 20, fontWeight='bold')
    s.text('hdr_title', 24, 34, 400, 24, title, 14, color=MUTED)
    if s.id in AREA_3D:
        s.button('nav_3d', 304, 9, 92, 24, '3D view ›', s3.button_3d(SCENE, AREA_3D[s.id]), size=12)
    x = 420
    for sid, label in NAV:
        w = {'refrigeration': 134, 'pasteuriser': 124, 'nh3': 112}.get(sid, 106)
        s.button(f'nav_{sid}', x, 12, w, 40, label, [{'do': 'open', 'screen': sid, 'as': 'replace'}],
                 active=(sid == s.id), size=14)
        x += w + 6
    s.button('nav_recipe', x + 6, 12, 96, 40, 'Recipe', [{'do': 'open', 'screen': 'recipe', 'as': 'popup'}])
    s.value('hdr_grade', 1676, 8, 104, 20, RCP['number'], 'product %.0f', 12, align='right', color=MUTED,
            fontFamily=None)
    s.value('hdr_cip', 1676, 32, 104, 20, CIPP['number'], 'CIP set %.0f', 12, align='right', color=MUTED,
            fontFamily=None)
    s.text('hdr_sim', 1790, 16, 110, 32, 'SIMULATION', 12, align='center', fontWeight='bold', color='#ffffff',
           background=MUTED)
def banner_expr(step_ref, names, idle='IDLE'):
    cases = [{'op': '==', 'v': i, 'out': n.split(' (')[0].upper()} for i, n in enumerate(names) if i > 0]
    return mp(v(step_ref), cases, idle)


def vessel(s, pid, x, y, w, h, level_ref=None, fill=MILK, label=None, actions=None, cone=True, dish=False):
    """A vertical vessel: body with an optional level fill, cone or dished bottom."""
    bottom = w * 0.35 if cone else 0
    body_h = h - bottom
    b = {'fillPercent': expr(f'clamp({v(level_ref)}, 0, 100)')} if level_ref else None
    s.add(f'{pid}_body', 'shape', x, y, w, body_h, shape='round_rect', radius=min(w / 2 if dish else 24, w / 4 + (8 if dish else 0)),
          fill=fill if level_ref else BODY, fillBackground=BODY, fillPercent=0 if level_ref else None,
          stroke=STROKE, strokeWidth=2, bindings=b, label=label, actions=actions)
    if cone:
        s.add(f'{pid}_cone', 'shape', x, y + body_h - 1, w, bottom, shape='polygon',
              points=[[0, 0], [w, 0], [w * 0.62, bottom], [w * 0.38, bottom]], fill=BODY, stroke=STROKE, strokeWidth=2,
              label=label, actions=actions)


def motor(s, pid, x, y, r, run_ref, trip_ref=None, actions=None, label=None):
    b = {'fill': mp(v(run_ref), [{'op': '>=', 'v': 1, 'out': DARK}], '#ffffff')}
    kw = {}
    if trip_ref:
        b['blink'] = bind(trip_ref)
        b['stroke'] = mp(v(trip_ref), [{'op': '>=', 'v': 1, 'out': ALARM}], STROKE)
        kw['blinkFill'] = '#f6c9c9'
    s.add(pid, 'shape', x, y, r, r, shape='ellipse', stroke=STROKE, strokeWidth=2, fill='#ffffff', bindings=b,
          actions=actions, label=label, **kw)
    s.text(f'{pid}_m', x, y, r, r, 'M', max(10, int(r * 0.45)), align='center', fontWeight='bold',
           bindings={'color': mp(v(run_ref), [{'op': '>=', 'v': 1, 'out': '#ffffff'}], INK)})


def pump(s, pid, x, y, run_ref, label, trip_ref=None):
    b = {'fill': mp(v(run_ref), [{'op': '>=', 'v': 1, 'out': DARK}], '#ffffff')}
    kw = {}
    if trip_ref:
        b['blink'] = bind(trip_ref)
        b['stroke'] = mp(v(trip_ref), [{'op': '>=', 'v': 1, 'out': ALARM}], STROKE)
        kw['blinkFill'] = '#f6c9c9'
    s.add(f'{pid}_c', 'shape', x, y, 44, 44, shape='ellipse', stroke=STROKE, strokeWidth=2, fill='#ffffff',
          bindings=b, **kw)
    s.add(f'{pid}_a', 'shape', x + 12, y + 10, 24, 24, shape='polygon', points=[[0, 0], [24, 12], [0, 24]],
          stroke=STROKE, strokeWidth=1.5,
          fill='#ffffff', bindings={'fill': mp(v(run_ref), [{'op': '>=', 'v': 1, 'out': '#ffffff'}], '#d5d9de')})
    s.text(f'{pid}_n', x - 20, y + 46, 84, 20, label, 12, align='center', fontWeight='bold')


def exchanger(s, pid, x, y, w, h, label, actions=None, above=False):
    """A plate or shell-and-tube heat exchanger: a box with a diagonal."""
    s.rect(f'{pid}_box', x, y, w, h, fill=BODY, stroke=STROKE, sw=2, radius=3, label=label, actions=actions)
    s.line(f'{pid}_d', [[x + 6, y + h - 6], [x + w - 6, y + 6]], color=STROKE, sw=2)
    s.text(f'{pid}_n', x - 30, y - 20 if above else y + h + 2, w + 60, 18, label, 12, align='center',
           fontWeight='bold')


def controller(s, pid, x, y, name, pv, sp, cv, fmt, actions=None, hi=None, w=176):
    """ISA-style controller box: name, PV, SP, output."""
    s.rect(f'{pid}_box', x, y, w, 96, fill='#ffffff', stroke=STROKE, sw=1, radius=3, actions=actions, label=name)
    s.text(f'{pid}_tag', x + 8, y + 4, w - 16, 20, name, 13, fontWeight='bold')
    for i, (lab, r, f) in enumerate([('PV', pv, fmt), ('SP', sp, fmt), ('OUT', cv, '%.0f %%')]):
        s.text(f'{pid}_{lab}_l', x + 8, y + 26 + i * 22, 36, 20, lab, 12, color=MUTED)
        b = {'color': mp(v(pv), [{'op': '>=', 'v': hi, 'out': ALARM}], INK)} if (lab == 'PV' and hi) else {}
        s.value(f'{pid}_{lab}', x + 44, y + 26 + i * 22, w - 52, 20, r, f, 14, align='right', bindings=b)


def steps_bar(s, pid, x, y, w, step_ref, names, h=26, size=11):
    n = len(names) - 1
    bw = w / n
    for i in range(1, n + 1):
        s.add(f'{pid}_s{i}', 'shape', x + (i - 1) * bw, y, bw - 3, h, shape='rect', stroke=STROKE, strokeWidth=1,
              fill='#ffffff', bindings={'fill': mp(v(step_ref), [{'op': '==', 'v': i, 'out': DARK}], '#ffffff')})
        short = names[i].split(' (')[0].replace(' & recirculation', '')
        s.text(f'{pid}_s{i}_t', x + (i - 1) * bw, y, bw - 3, h, short, size, align='center',
               bindings={'color': mp(v(step_ref), [{'op': '==', 'v': i, 'out': '#ffffff'}], INK)})


def bar_gauge(s, pid, x, y, w, h, r, lo, hi, limit=None, color=WATER, label=None):
    """A vertical bar from lo to hi with an optional limit line."""
    if label:
        s.text(f'{pid}_l', x - 40, y - 24, w + 80, 20, label, 12, color=MUTED, align='center')
    s.rect(f'{pid}_bg', x, y, w, h, fill='#ffffff', stroke=STROKE, sw=1, radius=0)
    b = {'scaleY': expr(f'clamp(({v(r)} - {lo}) / {hi - lo}, 0, 1)')}
    if limit is not None:
        b['fill'] = mp(v(r), [{'op': '>=', 'v': limit, 'out': ALARM}], color)
    s.add(pid, 'shape', x, y, w, h, shape='rect', fill=color, stroke='none', strokeWidth=0, originY=1, bindings=b)
    if limit is not None:
        ly = y + h * (1 - (limit - lo) / (hi - lo))
        s.add(f'{pid}_lim', 'shape', x - 8, ly - 1, w + 16, 2, shape='line', points=[[0, 1], [w + 16, 1]],
              stroke=ALARM, strokeWidth=2, dash='dash')


def card(s, pid, x, y, w, h, title, sub=None, actions=None):
    s.rect(f'{pid}_card', x, y, w, h)
    s.text(f'{pid}_title', x + 16, y + 8, w - 32, 28, title, 18, fontWeight='bold')
    if sub:
        s.text(f'{pid}_sub', x + 16, y + 34, w - 32, 20, sub, 12, color=MUTED)
    if actions:
        s.button(f'{pid}_fp', x + w - 136, y + 10, 120, 32, 'Faceplate', actions, size=13)


def trend(s, pid, x, y, w, h, refs):
    s.add(pid, 'trend', x, y, w, h, sensors=refs, lineColor=STROKE, pointsCount=180, showName=True)


screens = []


def pop(sid):
    return [{'do': 'open', 'screen': sid, 'as': 'popup'}]


def go(sid):
    return [{'do': 'open', 'screen': sid, 'as': 'replace'}]

def mode_buttons(s, y, mode, hold):
    s.text('mode', 20, y - 30, 250, 26, 'AUTO', 14, fontWeight='bold',
           bindings={'text': mp(v(mode), [{'op': '>=', 'v': 1, 'out': 'MANUAL'}], 'AUTO')})
    s.button('auto', 20, y, 120, 40, 'Auto', [{'do': 'write', 'tag': mode, 'mode': 'reset', 'confirm': True}])
    s.button('manual', 150, y, 120, 40, 'Manual', [{'do': 'write', 'tag': mode, 'mode': 'set', 'confirm': True}])
    if hold:
        s.button('hold', 290, y, 120, 40, 'Hold', [{'do': 'write', 'tag': hold, 'mode': 'set', 'confirm': True}])
        s.button('resume', 420, y, 120, 40, 'Resume', [{'do': 'write', 'tag': hold, 'mode': 'reset'}])
        s.text('held', 290, y - 30, 250, 26, 'HOLD REQUESTED', 12, fontWeight='bold', color='#ffffff', background=MUTED,
               align='center', bindings={'visible': expr(f'{v(hold)} >= 1')})


def entry(s, pid, x, y, w, label, r, fmt, lo, hi, dec):
    s.text(f'{pid}_l', x, y, w - 210, 34, label, 15, color=MUTED)
    s.rect(f'{pid}_box', x + w - 200, y, 200, 34, fill='#ffffff', stroke=STROKE, sw=1, radius=3, label=label,
           actions=[{'do': 'input', 'tag': r, 'min': lo, 'max': hi, 'decimals': dec, 'prompt': f'{label} ({lo}-{hi})'}])
    s.value(f'{pid}_v', x + w - 200, y, 190, 34, r, fmt, 17, align='right')



def names_of(r, names, idle='-'):
    return mp(v(r), [{'op': '==', 'v': i, 'out': n} for i, n in enumerate(names) if i > 0], idle)


def hbar(s, pid, x, y, w, h, value_expr, color=DARK, bg='#ffffff'):
    """A horizontal bar filled by value_expr (0..1)."""
    s.rect(f'{pid}_bg', x, y, w, h, fill=bg, stroke=STROKE, sw=1, radius=0)
    s.add(pid, 'shape', x, y, w, h, shape='rect', fill=color, stroke='none', strokeWidth=0, originX=0,
          bindings={'scaleX': expr(f'clamp({value_expr}, 0, 1)')})


def hvessel(s, pid, x, y, w, h, level_ref=None, fill=AMMONIA, label=None, actions=None):
    """A horizontal vessel (receiver, recirculator) with a level fill."""
    b = {'fillPercent': expr(f'clamp({v(level_ref)}, 0, 100)')} if level_ref else None
    s.add(f'{pid}_body', 'shape', x, y, w, h, shape='round_rect', radius=h / 2, fill=fill if level_ref else BODY,
          fillBackground=BODY, fillPercent=0 if level_ref else None, stroke=STROKE, strokeWidth=2, bindings=b,
          label=label, actions=actions)


def nh3_bar(s, pid, x, y, w, h, r, label, top=400.0):
    """A vertical ppm bar with the three stage lines."""
    s.text(f'{pid}_l', x - 30, y + h + 4, w + 60, 32, label, 11, align='center', color=MUTED, wrap=True)
    s.rect(f'{pid}_bg', x, y, w, h, fill='#ffffff', stroke=STROKE, sw=1, radius=0)
    sev = mp(v(r), [{'op': '>=', 'v': NH3_ALARM, 'out': ALARM}, {'op': '>=', 'v': NH3_WARN, 'out': WARN}], AMMONIA)
    s.add(pid, 'shape', x, y, w, h, shape='rect', fill=AMMONIA, stroke='none', strokeWidth=0, originY=1,
          bindings={'scaleY': expr(f'clamp({v(r)} / {top}, 0, 1)'), 'fill': sev})
    for lim, txt in ((NH3_WARN, '25'), (NH3_ALARM, '150'), (NH3_ESD, '300')):
        ly = y + h * (1 - lim / top)
        s.add(f'{pid}_lim{int(lim)}', 'shape', x - 6, ly - 1, w + 12, 2, shape='line', points=[[0, 1], [w + 12, 1]],
              stroke=ALARM if lim > NH3_WARN else WARN, strokeWidth=2, dash='dash')
    s.value(f'{pid}_v', x - 30, y - 26, w + 60, 22, r, '%.0f ppm', 14, align='center', fontWeight='bold',
            bindings={'color': mp(v(r), [{'op': '>=', 'v': NH3_WARN, 'out': ALARM}], INK)})


def result_text(s, pid, x, y, w, h, r, size=14):
    s.text(pid, x, y, w, h, '', size, align='center', fontWeight='bold', color='#ffffff', background=MUTED,
           bindings={'text': names_of(r, CIP_RESULTS, 'NO RUN YET'),
                     'background': mp(v(r), [{'op': '==', 'v': 3, 'out': ALARM}, {'op': '==', 'v': 1, 'out': DARK}],
                                      MUTED)})


def cip_steps_text(r):
    return names_of(r, [n.upper() for n in CIP_STEPS], 'IDLE')


PS_RUN = f'{v(PS["state"])} == 2 || {v(PS["state"])} == 3'
PS_FWD = f'{v(PS["state"])} == 2'
PS_DIV = f'{v(PS["fdv"])} >= 1'
RX_RUN = f'{v(RX["p101"])} >= 1'
FILL_RUN = f'{v(FL["run"])} >= 1'
MIX_TR = f'{v(MX["p201"])} >= 1'
PS_FP, MX_FP, PROG_FP = pop('ps301_faceplate'), pop('mx201_faceplate'), pop('cip_programs')


def ps_state_banner(s, pid, x, y, w, h, size=14):
    s.text(pid, x, y, w, h, '', size, align='center', fontWeight='bold', color='#ffffff', background=MUTED,
           bindings={'text': names_of(PS['state'], [n.upper() for n in PS_STATES], 'STOPPED'),
                     'background': mp(v(PS['state']), [{'op': '==', 'v': 3, 'out': ALARM}, {'op': '==', 'v': 2, 'out': DARK}],
                                      MUTED),
                     'blink': expr(f'{v(PS["state"])} == 3')})


# Overview -------------------------------------------------------------------------
ov = Screen(DEV, 'Plant overview', sim=True)
header(ov, 'Overview: milk in, product out, CIP, cooling')
ov.text('ov_flow', 30, 76, 1400, 24, 'Tankers  ›  silos  ›  mixing  ›  pasteuriser  ›  buffer tanks  ›  filler'
        '        CIP station cleans every object        ammonia plant cools the milk and the product', 14, color=MUTED)
for pid, x, w, title, target in [('s_rx', 30, 430, 'Receiving & silos', 'receiving'), ('s_mx', 470, 250, 'Mixing', 'mixing'),
                                 ('s_ps', 730, 620, 'Pasteuriser PS-301', 'pasteuriser'),
                                 ('s_fl', 1360, 530, 'Buffer & filling', 'filling')]:
    ov.rect(f'{pid}_fr', x, 106, w, 470, fill=PANEL, stroke=PANEL_LINE)
    ov.text(f'{pid}_h', x + 12, 112, w - 24, 24, title, 15, fontWeight='bold')
    ov.add(f'{pid}_go', 'shape', x, 106, w, 30, shape='rect', fill='none', stroke='none', strokeWidth=0,
           label=f'Open {title}', actions=go(target))
# receiving and silos
ov.rect('tanker', 46, 150, 110, 60, fill=BODY, stroke=STROKE, sw=2, radius=8, label='Tanker bay', actions=go('receiving'))
ov.text('tanker_t', 46, 150, 110, 60, 'Tanker bay', 13, align='center', fontWeight='bold')
pump(ov, 'p101', 70, 240, RX['p101'], 'P-101')
ov.flow('rx1', [[100, 210], [100, 240]], RX_RUN, MILK)
exchanger(ov, 'e101', 60, 320, 80, 50, 'E-101', actions=go('receiving'))
ov.flow('rx2', [[92, 284], [92, 320]], RX_RUN, MILK)
ov.value('rx_flow', 40, 400, 130, 22, RX['ft101'], '%.1f m³/h', 14, align='center')
ov.value('rx_tt', 40, 422, 130, 22, RX['tt101'], '%.1f °C', 14, align='center',
         bindings={'color': mp(v(RX['tt101']), [{'op': '>=', 'v': 6, 'out': ALARM}], INK)})
ov.flow('rx3', [[140, 345], [180, 345], [180, 470], [420, 470]], RX_RUN, MILK)
for i, (u, sl) in enumerate(SILOS.items()):
    x = 200 + i * 84
    vessel(ov, u, x, 160, 70, 230, sl['lt'], fill=MILK, label=sl['name'], actions=go('receiving'))
    ov.text(f'{u}_n', x - 10, 400, 90, 18, sl['name'], 12, align='center', fontWeight='bold')
    ov.value(f'{u}_l', x - 10, 418, 90, 18, sl['lt'], '%.0f %%', 12, align='center')
    ov.text(f'{u}_s', x - 6, 438, 82, 20, '', 10, align='center', fontWeight='bold', color='#ffffff', background=MUTED,
            bindings={'text': names_of(sl['state'], [n.upper() for n in SILO_STATES], 'EMPTY'),
                      'background': mp(v(sl['state']), [{'op': '==', 'v': 4, 'out': DARK}], MUTED)})
ov.flow('rx4', [[420, 470], [440, 470], [440, 300], [470, 300]], f'{v(MX["step"])} == 1', MILK)
# mixing
vessel(ov, 'mx201', 520, 170, 150, 230, MX['lt'], fill=PRODUCT, label='MX-201', actions=MX_FP)
motor(ov, 'mx201_m', 575, 146, 40, MX['agit'])
ov.text('mx_st', 480, 412, 230, 24, 'IDLE', 13, align='center', fontWeight='bold', color='#ffffff', background=MUTED,
        bindings={'text': banner_expr(MX['step'], MIX_NAMES)})
ov.value('mx_b', 480, 442, 230, 20, MX['batch'], 'batch %06.0f', 13, align='center', color=MUTED)
ov.text('mx_p', 480, 464, 230, 20, '', 13, align='center', bindings={'text': names_of(MX['product'], ['-'] + [p[0] for p in PRODUCTS])})
ov.value('mx_s', 480, 488, 230, 20, MX['sugar'], 'sugar %.0f kg', 13, align='center', color=MUTED)
ov.value('mx_t', 480, 510, 230, 20, MX['tt'], '%.1f °C', 13, align='center')
ov.flow('mx1', [[670, 330], [712, 330], [712, 420], [760, 420]], MIX_TR, PRODUCT)
# pasteuriser (simplified)
vessel(ov, 'bt301', 760, 340, 60, 110, PS['bt'], fill=PRODUCT, label='BT-301', actions=PS_FP)
ov.text('bt301_n', 745, 452, 90, 18, 'BT-301', 12, align='center', fontWeight='bold')
for j, (pid, lab) in enumerate([('e301', 'Regen'), ('e302', 'Heating'), ('e303', 'Cooling')]):
    exchanger(ov, pid, 860 + j * 120, 330, 90, 60, lab, actions=PS_FP, above=True)
ov.flow('ps1', [[820, 400], [840, 400], [840, 360], [860, 360]], PS_RUN, PRODUCT)
ov.flow('ps2', [[950, 350], [980, 350]], PS_RUN, PRODUCT)
ov.line('tube', [[1025, 390], [1025, 470], [1045, 470], [1045, 410], [1065, 410], [1065, 470], [1085, 470], [1085, 410],
                 [1105, 410], [1105, 470]], color=STROKE, sw=4)
ov.text('tube_n', 1000, 474, 140, 18, 'holding tube', 11, align='center', color=MUTED)
ov.flow('ps3', [[1105, 470], [1105, 500], [1150, 500]], PS_RUN, PRODUCT)
ov.add('fdv', 'shape', 1150, 486, 30, 30, shape='polygon', points=[[0, 0], [30, 30], [30, 0], [0, 30]], stroke=STROKE,
       strokeWidth=2, fill='#ffffff', label='FDV-301', actions=PS_FP,
       bindings={'fill': mp(v(PS['fdv']), [{'op': '>=', 'v': 1, 'out': ALARM}], '#ffffff'), 'blink': bind(PS['fdv'])})
ov.text('fdv_n', 1130, 518, 70, 16, 'FDV-301', 11, align='center', fontWeight='bold')
ov.flow('ps_fwd', [[1180, 500], [1200, 500], [1200, 360], [1220, 360]], PS_FWD, PRODUCT)
ov.flow('ps_div', [[1165, 486], [1165, 276], [790, 276], [790, 340]], PS_DIV, ALARM)
ov.flow('ps_out', [[1310, 360], [1340, 360]], PS_FWD, PRODUCT)
ps_state_banner(ov, 'ps_st', 760, 150, 270, 30, 15)
ov.value('ps_hold', 1040, 146, 300, 40, PS['t_hold'], '%.1f °C', 30, align='right', fontWeight='bold',
         bindings={'color': mp(v(PS['fdv']), [{'op': '>=', 'v': 1, 'out': ALARM}], INK)})
ov.text('ps_hold_l', 1040, 186, 300, 18, 'TT-304 holding tube (legal)', 12, align='right', color=MUTED)
ov.value('ps_sp', 1040, 206, 300, 20, PS['tic_sp'], 'setpoint %.1f °C', 13, align='right', color=MUTED)
ov.value('ps_lim', 1040, 226, 300, 20, PS['limit'], 'divert below %.1f °C', 13, align='right', color=MUTED)
ov.value('ps_flow', 760, 190, 270, 24, PS['ft'], '%.2f m³/h', 18, align='left')
ov.value('ps_hs', 760, 216, 270, 20, PS['hold_s'], 'holding %.1f s', 13, align='left', color=MUTED)
ov.value('ps_tout', 760, 238, 270, 20, PS['t_out'], 'product out %.1f °C', 13, align='left', color=MUTED)
ov.value('ps_dv', 760, 540, 580, 20, PS['div_no'], 'last divert no. %06.0f', 12, align='left', color=MUTED)
# buffer and filling
for i, (u, lab) in enumerate([('bt401', 'BT-401'), ('bt402', 'BT-402')]):
    x = 1400 + i * 110
    vessel(ov, u, x, 180, 80, 200, FL[f'{u}_lt'], fill=PRODUCT, label=lab, actions=go('filling'), cone=False)
    ov.text(f'{u}_n', x - 10, 386, 100, 18, lab, 12, align='center', fontWeight='bold')
    ov.value(f'{u}_l', x - 10, 404, 100, 18, FL[f'{u}_lt'], '%.0f %%', 12, align='center')
ov.flow('fl1', [[1340, 360], [1360, 360], [1360, 420], [1590, 420], [1590, 300], [1640, 300]], FILL_RUN, PRODUCT)
ov.rect('f501', 1640, 230, 220, 150, fill=BODY, stroke=STROKE, sw=2, radius=6, label='F-501', actions=go('filling'))
ov.text('f501_n', 1650, 236, 200, 22, 'F-501 filler', 14, fontWeight='bold')
ov.text('f501_s', 1650, 262, 200, 22, 'STOPPED', 12, fontWeight='bold',
        bindings={'text': mp(v(FL['run']), [{'op': '>=', 'v': 1, 'out': 'RUNNING'}], 'STOPPED (line CIP)')})
ov.value('f501_v', 1650, 290, 200, 34, FL['speed'], '%.0f /h', 26, align='right', fontWeight='bold')
ov.value('f501_c', 1650, 330, 200, 20, FL['bottles'], '%.0f bottles', 12, align='right', color=MUTED)
ov.value('bt_t', 1380, 440, 480, 20, FL['bt401_tt'], 'BT-401 %.1f °C', 13, color=MUTED)
ov.value('bt_t2', 1380, 462, 480, 20, FL['bt402_tt'], 'BT-402 %.1f °C', 13, color=MUTED)
# CIP panel
ov.rect('cip_panel', 30, 590, 640, 470)
ov.text('cip_h', 46, 598, 400, 26, 'CIP station', 16, fontWeight='bold')
ov.button('cip_go', 530, 598, 124, 32, 'CIP screen', go('cip'), size=13)
for k, line in enumerate(['cip1', 'cip2']):
    c = CIP[line]
    y0 = 640 + k * 200
    ov.text(f'{line}_n', 46, y0, 300, 24, f'{c["name"]}: {c["label"]}', 14, fontWeight='bold')
    ov.text(f'{line}_st', 46, y0 + 28, 290, 28, 'IDLE', 13, align='center', fontWeight='bold', color='#ffffff',
            background=MUTED, bindings={'text': cip_steps_text(c['step']),
                                        'background': mp(v(c['step']), [{'op': '>=', 'v': 1, 'out': DARK}], MUTED)})
    ov.text(f'{line}_o', 46, y0 + 60, 300, 22, '', 14, bindings={'text': names_of(c['obj'], OBJ_NAMES, 'no run')})
    ov.value(f'{line}_r', 46, y0 + 84, 300, 20, c['run'], 'run %06.0f', 12, color=MUTED)
    ov.value(f'{line}_t', 360, y0, 290, 26, c['rt'], 'return %.1f °C', 18, align='right', fontWeight='bold')
    ov.value(f'{line}_c', 360, y0 + 28, 290, 22, c['cond'], '%.1f mS/cm', 15, align='right')
    ov.value(f'{line}_h', 360, y0 + 54, 290, 22, c['hold_min'], 'hold %.1f min', 15, align='right')
    ov.value(f'{line}_rq', 360, y0 + 78, 290, 20, c['req_h'], 'of %.0f min required', 12, align='right', color=MUTED)
    ov.text(f'{line}_lr', 46, y0 + 112, 160, 26, 'last result', 12, color=MUTED)
    result_text(ov, f'{line}_res', 160, y0 + 110, 180, 28, c['result'], 13)
    ov.button(f'{line}_fp', 530, y0 + 108, 124, 32, 'Faceplate', pop(f'{line}_faceplate'), size=13)
    ov.text(f'{line}_lo', 360, y0 + 112, 160, 26, 'TEMP. LOW', 12, align='center', fontWeight='bold', color='#ffffff',
            background=ALARM, bindings={'visible': expr(f'{v(c["t_low"])} >= 1 || {v(c["c_low"])} >= 1'),
                                        'text': mp(v(c['t_low']), [{'op': '>=', 'v': 1, 'out': 'TEMP. LOW'}], 'CONC. LOW'),
                                        'blink': expr('1 == 1')})
# refrigeration panel
ov.rect('rf_panel', 680, 590, 640, 470)
ov.text('rf_h', 696, 598, 400, 26, 'Ammonia refrigeration', 16, fontWeight='bold')
ov.button('rf_go', 1180, 598, 124, 32, 'Refrigeration', go('refrigeration'), size=13)
for k, c in enumerate(COMP):
    m = COMP[c]
    x0 = 696 + k * 206
    ov.rect(f'{c}_card', x0, 640, 196, 130, fill='#ffffff', stroke=PANEL_LINE, label=m['name'], actions=pop(f'{c}_faceplate'))
    motor(ov, f'{c}_m', x0 + 10, 650, 36, m['run'], m['hp'], actions=pop(f'{c}_faceplate'), label=m['name'])
    ov.text(f'{c}_n', x0 + 54, 650, 130, 22, m['name'], 14, fontWeight='bold')
    ov.text(f'{c}_s', x0 + 54, 672, 136, 18, '', 11, color=MUTED,
            bindings={'text': expr(f'{v(m["hp"])} >= 1 ? "HP CUTOUT" : ({v(m["run"])} >= 1 ? "running" : "standby")')})
    hbar(ov, f'{c}_sl', x0 + 10, 704, 176, 18, f'{v(m["slide"])} / 100')
    ov.value(f'{c}_slv', x0 + 10, 726, 176, 20, m['slide'], 'slide %.0f %%', 12, align='right')
    ov.value(f'{c}_kw', x0 + 10, 746, 176, 20, m['kw'], '%.0f kW', 12, align='right', color=MUTED)
ov.rows_of('rf', 696, 786, 600, [
    ('Suction (PT-710)', RF['suct_pt'], '%.2f bar'), ('Saturated suction', RF['suct_tt'], '%.1f °C', -3),
    ('Discharge (PT-720)', RF['disc_pt'], '%.2f bar', 15), ('Saturated condensing', RF['disc_tt'], '%.1f °C'),
    ('Ice water supply', RF['iw_sup'], '%.2f °C', 3), ('Load / power', RF['load'], '%.0f kW'),
    ('COP (estimate)', RF['cop'], '%.2f'), ('LPR-740 level', RF['lpr'], '%.0f %%', 60)], size=14, step=32, label_w=280)
# NH3 panel
ov.rect('nh3_panel', 1330, 590, 560, 470)
ov.text('nh3_h', 1346, 598, 400, 26, 'Ammonia detection', 16, fontWeight='bold')
ov.button('nh3_go', 1750, 598, 124, 32, 'NH3 safety', go('nh3'), size=13)
for k, (key, label) in enumerate(NH3_SENSORS):
    nh3_bar(ov, f'ov_{key}', 1380 + k * 100, 680, 40, 260, NH3[key], label.split(' ', 1)[0])
ov.text('nh3_stage', 1346, 1000, 528, 40, 'NORMAL', 18, align='center', fontWeight='bold', color='#ffffff',
        background=MUTED,
        bindings={'text': names_of(NH3S['stage'], ['NORMAL', 'WARNING 25 ppm', 'ALARM 150 ppm: VENTILATION', 'ESD: PLANT STOPPED'], 'NORMAL'),
                  'background': mp(v(NH3S['stage']), [{'op': '>=', 'v': 2, 'out': ALARM}, {'op': '>=', 'v': 1, 'out': WARN}], MUTED),
                  'blink': expr(f'{v(NH3S["stage"])} >= 2')})
screens.append(ov)

# Receiving & silos ---------------------------------------------------------------
rs = Screen('receiving', 'Receiving & silos')
header(rs, 'Tanker receiving, raw milk cooling and silos')
rs.rect('bay', 30, 90, 520, 560)
rs.text('bay_h', 46, 96, 400, 26, 'Tanker bay and cooling', 16, fontWeight='bold')
rs.rect('tanker', 60, 150, 220, 90, fill=BODY, stroke=STROKE, sw=2, radius=30, label='Tanker')
rs.text('tanker_t', 60, 150, 220, 90, 'Milk tanker', 15, align='center', fontWeight='bold')
rs.add('tanker_w1', 'shape', 90, 236, 30, 30, shape='ellipse', fill=DARK, stroke=STROKE, strokeWidth=1)
rs.add('tanker_w2', 'shape', 220, 236, 30, 30, shape='ellipse', fill=DARK, stroke=STROKE, strokeWidth=1)
pump(rs, 'p101', 310, 300, RX['p101'], 'P-101')
rs.flow('r1', [[280, 200], [332, 200], [332, 300]], RX_RUN, MILK)
exchanger(rs, 'e101', 290, 420, 90, 60, 'E-101 plate cooler')
rs.flow('r2', [[332, 344], [332, 420]], RX_RUN, MILK)
rs.line('iw1', [[380, 440], [440, 440]], color=WATER, sw=4)
rs.line('iw2', [[380, 460], [440, 460]], color=WATER, sw=4)
rs.text('iw_t', 446, 436, 100, 30, 'ice water', 12, color=MUTED)
rs.flow('r3', [[335, 480], [335, 560], [560, 560]], RX_RUN, MILK)
rs.rows_of('rx', 60, 590, 470, [('Receiving flow FT-101', RX['ft101'], '%.1f m³/h'),
                                ('Raw milk after E-101', RX['tt101'], '%.1f °C', 6)], size=15, step=30, label_w=300)
rs.text('rx_to', 60, 330, 220, 60, '', 14, fontWeight='bold', wrap=True,
        bindings={'text': names_of(RX['target'], ['', 'into SI-101', 'into SI-102', 'into SI-103'], 'no tanker')})
for i, (u, sl) in enumerate(SILOS.items()):
    x = 600 + i * 430
    rs.rect(f'{u}_card', x, 90, 410, 560)
    rs.text(f'{u}_h', x + 16, 96, 380, 26, f'{sl["name"]} raw milk silo ({SILO_M3:.0f} m³)', 16, fontWeight='bold')
    vessel(rs, u, x + 40, 140, 150, 380, sl['lt'], fill=MILK, label=sl['name'])
    motor(rs, f'{u}_m', x + 95, 120, 40, sl['agit'])
    rs.value(f'{u}_lv', x + 200, 150, 190, 44, sl['lt'], '%.0f %%', 34, align='right', fontWeight='bold')
    rs.text(f'{u}_ll', x + 200, 194, 190, 18, 'level', 12, align='right', color=MUTED)
    rs.value(f'{u}_tv', x + 200, 222, 190, 34, sl['tt'], '%.1f °C', 26, align='right',
             bindings={'color': mp(v(sl['tt']), [{'op': '>=', 'v': 6, 'out': ALARM}], INK)})
    rs.text(f'{u}_tl', x + 200, 256, 190, 18, 'milk temperature', 12, align='right', color=MUTED)
    rs.text(f'{u}_st', x + 200, 290, 190, 30, '', 14, align='center', fontWeight='bold', color='#ffffff',
            background=MUTED, bindings={'text': names_of(sl['state'], [n.upper() for n in SILO_STATES], 'EMPTY'),
                                        'background': mp(v(sl['state']), [{'op': '==', 'v': 4, 'out': DARK}], MUTED)})
    rs.text(f'{u}_cip', x + 200, 330, 190, 60, 'CIP-1 is cleaning this silo', 12, color=MUTED, wrap=True, align='right',
            bindings={'visible': expr(f'{v(sl["state"])} == 4')})
    rs.value(f'{u}_m3', x + 16, 560, 380, 24, sl['lt'], f'%.0f %% of {SILO_M3:.0f} m³', 14, color=MUTED)
    rs.text(f'{u}_a', x + 16, 590, 380, 24, '', 14,
            bindings={'text': mp(v(sl['agit']), [{'op': '>=', 'v': 1, 'out': 'agitator running'}], 'agitator stopped')})
for j, r in enumerate([SILOS['si101']['lt'], SILOS['si102']['lt'], SILOS['si103']['lt'], RX['tt101']]):
    trend(rs, f'tr{j}', 30 + j * 470, 670, 450, 390, [r])
screens.append(rs)

# Mixing ---------------------------------------------------------------------------
ms = Screen('mixing', 'Mixing')
header(ms, 'Batching: base, dosing, mixing, QC, transfer')
ms.rect('mx_card', 30, 90, 900, 600)
ms.text('mx_h', 46, 96, 600, 26, 'MX-201 mixing tank (12 m³)', 16, fontWeight='bold')
ms.button('mx_fp', 790, 96, 124, 32, 'Faceplate', MX_FP, size=13)
ms.rect('hopper', 120, 150, 150, 100, fill=BODY, stroke=STROKE, sw=2, radius=4, label='Powder hopper')
ms.text('hopper_t', 120, 150, 150, 60, 'Powder hopper\nsugar, cocoa, stabiliser', 12, align='center', wrap=True)
motor(ms, 'sc201', 175, 260, 40, MX['feeder'])
ms.text('sc201_n', 140, 302, 110, 18, 'SC-201', 12, align='center', fontWeight='bold')
ms.flow('m1', [[195, 300], [195, 330], [380, 330]], f'{v(MX["feeder"])} >= 1', PRODUCT)
ms.flow('m0', [[40, 380], [380, 380]], f'{v(MX["step"])} == 1', MILK)
ms.text('m0_t', 46, 352, 300, 22, 'base liquid from the silos', 12, color=MUTED)
vessel(ms, 'mx201', 380, 170, 230, 420, MX['lt'], fill=PRODUCT, label='MX-201')
motor(ms, 'mx201_m', 470, 140, 50, MX['agit'])
pump(ms, 'p201', 680, 600, MX['p201'], 'P-201')
ms.flow('m2', [[495, 590], [495, 622], [680, 622]], MIX_TR, PRODUCT)
ms.flow('m3', [[724, 622], [920, 622]], MIX_TR, PRODUCT)
ms.text('m3_t', 730, 590, 190, 22, 'to pasteuriser BT-301', 12, color=MUTED)
ms.text('mx_st', 640, 150, 270, 34, 'IDLE', 16, align='center', fontWeight='bold', color='#ffffff', background=MUTED,
        bindings={'text': banner_expr(MX['step'], MIX_NAMES)})
ms.value('mx_bn', 640, 190, 270, 24, MX['batch'], 'batch %06.0f', 15, align='center')
ms.value('mx_tm', 640, 216, 270, 22, MX['step_min'], '%.1f min in this step', 13, align='center', color=MUTED)
ms.rows_of('mxv', 640, 260, 270, [('Level', MX['lt'], '%.0f %%'), ('Temperature', MX['tt'], '%.1f °C'),
                                  ('Base liquid', MX['base'], '%.0f L'), ('Sugar', MX['sugar'], '%.0f kg'),
                                  ('Flavour', MX['flavour'], '%.0f kg'), ('Stabiliser', MX['stab'], '%.1f kg')],
           size=14, step=32, label_w=130)
steps_bar(ms, 'mx_steps', 46, 650, 860, MX['step'], MIX_NAMES, h=28, size=12)
ms.rect('rcp_card', 950, 90, 940, 600)
ms.text('rcp_h', 966, 96, 600, 26, 'Product recipe in use', 16, fontWeight='bold')
ms.text('rcp_n', 966, 130, 900, 30, '', 20, fontWeight='bold',
        bindings={'text': names_of(RCP['number'], ['-'] + [p[0] for p in PRODUCTS], 'no recipe')})
ms.button('rcp_b', 1750, 96, 124, 32, 'Recipe', pop('recipe'), size=13)
ms.text('rcp_c1', 966, 176, 300, 22, 'per batch', 13, color=MUTED)
ms.text('rcp_c2', 1300, 176, 260, 22, 'recipe', 13, color=MUTED, align='right')
ms.text('rcp_c3', 1580, 176, 280, 22, 'this batch', 13, color=MUTED, align='right')
for j, (lab, rr, act, fmt) in enumerate([('Base liquid', RCP['base'], MX['base'], '%.0f L'), ('Sugar', RCP['sugar'], MX['sugar'], '%.0f kg'),
                                         ('Flavour / concentrate', RCP['flavour'], MX['flavour'], '%.0f kg'),
                                         ('Stabiliser', RCP['stab'], MX['stab'], '%.1f kg')]):
    y = 206 + j * 44
    ms.text(f'rc{j}_l', 966, y, 330, 36, lab, 16, color=MUTED)
    ms.value(f'rc{j}_r', 1300, y, 260, 36, rr, fmt, 20, align='right')
    ms.value(f'rc{j}_a', 1580, y, 280, 36, act, fmt, 20, align='right', fontWeight='bold')
ms.text('rcp_note', 966, 400, 900, 60, 'Load another product under Recipes or on the Recipe popup: the next dosing step '
        'uses its amounts, and the pasteuriser follows its holding temperature and flow.', 13, color=MUTED, wrap=True)
trend(ms, 'tr0', 30, 710, 920, 350, [MX['lt']])
trend(ms, 'tr1', 970, 710, 920, 350, [MX['tt']])
screens.append(ms)

# Pasteuriser ----------------------------------------------------------------------
pa = Screen('pasteuriser', 'Pasteuriser')
header(pa, 'HTST: regeneration, heating, holding, divert')
pa.rect('p_card', 30, 90, 1860, 620)
ps_state_banner(pa, 'st', 46, 100, 320, 36, 17)
pa.button('fp', 1750, 100, 124, 32, 'Faceplate', PS_FP, size=13)
# raw side: balance tank, feed pump, regeneration, homogeniser, heating, holding tube
vessel(pa, 'bt301', 70, 250, 100, 180, PS['bt'], fill=PRODUCT, label='BT-301', actions=PS_FP)
pa.text('bt301_n', 50, 436, 140, 20, 'BT-301 balance tank', 12, align='center', fontWeight='bold')
pa.value('bt301_v', 50, 456, 140, 20, PS['bt'], '%.0f %%', 13, align='center')
pump(pa, 'p301', 196, 290, PS['on'], 'P-301')
pa.flow('f0', [[170, 312], [196, 312]], PS_RUN, PRODUCT)
pa.flow('f1', [[240, 312], [300, 312]], PS_RUN, PRODUCT)
exchanger(pa, 'regen', 300, 270, 220, 84, 'E-301 regeneration (raw side)', actions=PS_FP, above=True)
pa.value('t301', 300, 360, 110, 20, PS['t_raw'], 'in %.1f °C', 12)
pa.value('t302', 410, 360, 110, 20, PS['t_regen'], 'out %.1f °C', 12, align='right')
pa.rect('h301', 560, 272, 110, 80, fill=BODY, stroke=STROKE, sw=2, radius=4, label='H-301', actions=PS_FP)
pa.text('h301_n', 560, 276, 110, 20, 'H-301', 13, align='center', fontWeight='bold')
pa.value('h301_v', 560, 300, 110, 22, PS['hom_pt'], '%.0f bar', 15, align='center')
pa.text('h301_l', 560, 324, 110, 18, 'homogeniser', 11, align='center', color=MUTED)
pa.flow('f2', [[520, 312], [560, 312]], PS_RUN, PRODUCT)
exchanger(pa, 'heat', 710, 270, 160, 84, 'E-302 heating', actions=PS_FP, above=True)
pa.flow('f3', [[670, 312], [710, 312]], PS_RUN, PRODUCT)
pa.value('t303', 710, 360, 160, 20, PS['t_heat'], 'out %.1f °C', 12, align='center')
pa.line('hw1', [[760, 380], [760, 400]], color=HOTW, sw=5)
pa.line('hw2', [[820, 380], [820, 400]], color=HOTW, sw=5)
pa.rect('hwset', 690, 400, 200, 76, fill=BODY, stroke=STROKE, sw=2, radius=4, label='Hot-water set', actions=PS_FP)
pa.text('hwset_n', 696, 404, 190, 20, 'Hot-water set', 13, fontWeight='bold')
pa.value('hwset_t', 696, 428, 190, 20, PS['t_hw'], 'TT-305 %.1f °C', 13)
pa.value('hwset_s', 696, 450, 190, 20, PS['steam'], 'steam %.0f kg/h', 13, color=MUTED)
TUBE = [[870, 312], [910, 312], [910, 236], [950, 236], [950, 312], [990, 312], [990, 236], [1030, 236], [1030, 312],
        [1070, 312], [1070, 236], [1110, 236], [1110, 312], [1160, 312]]
pa.line('tube', TUBE, color=STROKE, sw=6)
pa.flow('tube_f', TUBE, PS_RUN, PRODUCT)
pa.text('tube_n', 890, 208, 240, 22, 'holding tube', 13, align='center', fontWeight='bold')
pa.value('tube_s', 890, 326, 240, 20, PS['hold_s'], 'holding time %.1f s', 13, align='center')
pa.add('fdv', 'shape', 1160, 290, 44, 44, shape='polygon', points=[[0, 0], [44, 44], [44, 0], [0, 44]], stroke=STROKE,
       strokeWidth=2, fill='#ffffff', label='FDV-301', actions=PS_FP,
       bindings={'fill': mp(v(PS['fdv']), [{'op': '>=', 'v': 1, 'out': ALARM}], '#ffffff'), 'blink': bind(PS['fdv'])})
pa.text('fdv_n', 1210, 290, 100, 20, 'FDV-301', 13, fontWeight='bold')
pa.text('fdv_s', 1210, 312, 120, 22, 'FORWARD', 13, fontWeight='bold',
        bindings={'text': mp(v(PS['fdv']), [{'op': '>=', 'v': 1, 'out': 'DIVERT'}], 'FORWARD'),
                  'color': mp(v(PS['fdv']), [{'op': '>=', 'v': 1, 'out': ALARM}], INK)})
# divert: back to the balance tank
pa.flow('div', [[1182, 290], [1182, 180], [120, 180], [120, 250]], PS_DIV, ALARM)
pa.text('div_t', 400, 156, 500, 22, 'divert: back to the balance tank (FDV-301 on low holding temperature)', 12, color=MUTED)
# forward: cooling side of the regeneration, then ice water, to the buffer tanks
pa.flow('fwd', [[1182, 334], [1182, 520], [520, 520]], PS_FWD, PRODUCT)
exchanger(pa, 'regen2', 300, 490, 220, 60, 'E-301 regeneration (cooling side)', actions=PS_FP)
pa.text('fwd_t', 760, 496, 400, 20, 'forward: pasteurised product heats the raw product', 12, color=MUTED)
pa.flow('c1', [[300, 520], [270, 520], [270, 640], [1380, 640]], PS_FWD, PRODUCT)
pa.value('t306', 560, 616, 220, 20, PS['t_cool'], 'after regeneration %.1f °C', 12)
exchanger(pa, 'cool', 1380, 610, 160, 60, 'E-303 ice-water cooling', actions=PS_FP, above=True)
pa.flow('c2', [[1540, 640], [1870, 640]], PS_FWD, PRODUCT)
pa.text('c2_t', 1560, 614, 300, 20, 'to buffer tanks BT-401/402', 12, color=MUTED)
controller(pa, 'tic304', 1380, 160, 'TIC-304', PS['t_hold'], PS['tic_sp'], PS['tic_cv'], '%.1f °C', actions=PS_FP, w=240)
pa.value('lim', 1640, 166, 230, 22, PS['limit'], 'divert below %.1f °C', 13, align='right', color=MUTED)
pa.value('out', 1640, 196, 230, 30, PS['t_out'], '%.1f °C', 22, align='right', fontWeight='bold',
         bindings={'color': mp(v(PS['t_out']), [{'op': '>=', 'v': 6, 'out': ALARM}], INK)})
pa.text('out_l', 1640, 226, 230, 18, 'TT-307 product out', 12, align='right', color=MUTED)
pa.rows_of('kv', 1380, 290, 490, [('Flow FT-301', PS['ft'], '%.2f m³/h'), ('Pressure difference PDT-301', PS['pdt'], '%.2f bar'),
                                  ('Regeneration', PS['regen'], '%.0f %%'), ('Divert number', PS['div_no'], '%06.0f')],
           size=14, step=30, label_w=300)
pa.text('div_banner', 46, 670, 1300, 32, 'DIVERTING: holding tube below the legal temperature, product returns to BT-301',
        15, align='center', fontWeight='bold', color='#ffffff', background=ALARM,
        bindings={'visible': expr(PS_DIV), 'blink': expr(PS_DIV)})
trend(pa, 'tr0', 30, 720, 920, 340, [PS['t_hold']])
trend(pa, 'tr1', 970, 720, 920, 340, [PS['ft'], PS['t_out']])
screens.append(pa)

# Buffer & filling -----------------------------------------------------------------
fs = Screen('filling', 'Buffer & filling')
header(fs, 'Buffer tanks and filler')
for i, (u, lab) in enumerate([('bt401', 'BT-401 buffer tank 1'), ('bt402', 'BT-402 buffer tank 2')]):
    x = 30 + i * 440
    fs.rect(f'{u}_card', x, 90, 420, 600)
    fs.text(f'{u}_h', x + 16, 96, 380, 26, lab, 16, fontWeight='bold')
    vessel(fs, u, x + 40, 150, 160, 400, FL[f'{u}_lt'], fill=PRODUCT, label=lab, cone=False)
    fs.value(f'{u}_lv', x + 210, 160, 190, 44, FL[f'{u}_lt'], '%.0f %%', 34, align='right', fontWeight='bold')
    fs.value(f'{u}_tv', x + 210, 214, 190, 34, FL[f'{u}_tt'], '%.1f °C', 26, align='right',
             bindings={'color': mp(v(FL[f'{u}_tt']), [{'op': '>=', 'v': 6, 'out': ALARM}], INK)})
    fs.text(f'{u}_cip', x + 210, 270, 190, 60, 'empty: cleaned by CIP-1', 13, color=MUTED, wrap=True, align='right',
            bindings={'visible': expr(f'{v(FL[u + "_lt"])} < 1')})
fs.flow('fl1', [[240, 560], [240, 640], [900, 640]], FILL_RUN, PRODUCT)
fs.flow('fl2', [[680, 560], [680, 640]], FILL_RUN, PRODUCT)
fs.rect('f_card', 910, 90, 980, 600)
fs.text('f_h', 926, 96, 600, 26, 'F-501 filler', 16, fontWeight='bold')
vessel(fs, 'ft501', 960, 160, 120, 140, FL['ft501_lt'], fill=PRODUCT, label='FT-501', cone=False)
fs.text('ft501_n', 940, 306, 160, 20, 'FT-501 filler bowl', 12, align='center', fontWeight='bold')
for b in range(8):
    fs.rect(f'bottle{b}', 1140 + b * 52, 420, 34, 90, fill=PRODUCT, stroke=STROKE, sw=1.5, radius=8,
            bindings={'visible': expr(FILL_RUN)})
fs.line('conv', [[1120, 512], [1560, 512]], color=STROKE, sw=6)
fs.text('f_st', 1140, 160, 400, 40, 'STOPPED', 22, fontWeight='bold',
        bindings={'text': mp(v(FL['run']), [{'op': '>=', 'v': 1, 'out': 'RUNNING'}], 'STOPPED: filler line in CIP')})
fs.value('f_sp', 1140, 210, 400, 50, FL['speed'], '%.0f bottles/h', 36, fontWeight='bold')
fs.value('f_fl', 1140, 266, 400, 30, FL['flow'], '%.2f m³/h', 20)
fs.value('f_ct', 1140, 300, 400, 26, FL['bottles'], 'counter %.0f', 15, color=MUTED)
fs.text('f_note', 926, 560, 940, 60, 'The filler line L-501 is cleaned twice a day by CIP-2; the buffer tanks by CIP-1 '
        'when they have run empty.', 13, color=MUTED, wrap=True)
trend(fs, 'tr0', 30, 710, 600, 350, [FL['bt401_lt'], FL['bt402_lt']])
trend(fs, 'tr1', 650, 710, 600, 350, [FL['speed']])
trend(fs, 'tr2', 1270, 710, 620, 350, [FL['bt401_tt'], FL['bt402_tt']])
screens.append(fs)

# CIP station ----------------------------------------------------------------------
cs = Screen('cip', 'CIP station')
header(cs, 'Tanks, circuits, phases, checks, recovery')
cs.rect('tanks', 30, 84, 980, 330)
cs.text('tanks_h', 46, 90, 400, 26, 'Station tanks', 16, fontWeight='bold')
for j, (key, lab, col, extra) in enumerate([('tk601', 'TK-601 caustic', CAUSTIC, 'tk601_cc'), ('tk602', 'TK-602 acid', ACID, 'tk602_cc'),
                                            ('tk603', 'TK-603 hot water', HOTW, None), ('tk604', 'TK-604 recovered water', WATER, None)]):
    x = 60 + j * 236
    vessel(cs, key, x + 30, 130, 90, 170, ST[f'{key}_lt'], fill=col, label=lab, cone=False)
    cs.text(f'{key}_n', x - 10, 304, 210, 20, lab, 13, align='center', fontWeight='bold')
    cs.value(f'{key}_l', x + 126, 140, 90, 22, ST[f'{key}_lt'], '%.0f %%', 15, align='right')
    if f'{key}_tt' in ST:
        cs.value(f'{key}_t', x + 126, 164, 90, 22, ST[f'{key}_tt'], '%.0f °C', 15, align='right')
    if extra:
        cs.value(f'{key}_c', x + 126, 188, 90, 22, ST[extra], '%.2f %%', 15, align='right', fontWeight='bold')
for j, (key, lab, run, ibc) in enumerate([('p601d', 'P-601D', ST['p601d'], ST['ibc_c']), ('p602d', 'P-602D', ST['p602d'], ST['ibc_a'])]):
    x = 60 + j * 236
    motor(cs, key, x + 10, 340, 30, run)
    cs.text(f'{key}_n', x + 46, 340, 80, 30, lab, 12, fontWeight='bold')
    cs.value(f'{key}_ibc', x + 110, 340, 110, 30, ibc, 'drum %.0f %%', 12, align='right', color=MUTED)
cs.text('rec_note', 540, 336, 460, 60, 'Chemicals return to their tanks while the return conductivity shows the front '
        '(recovery); the last rinse is kept for the next pre-rinse.', 12, color=MUTED, wrap=True)
cs.rect('prog', 1020, 84, 870, 330)
cs.text('prog_h', 1036, 90, 600, 26, 'Programs in use (CIP set)', 16, fontWeight='bold')
cs.button('prog_b', 1730, 90, 144, 32, 'CIP programs', PROG_FP, size=13)
cols = ['Object type', 'Caustic', 'Acid', 'Sanitise']
for i, ccol in enumerate(cols):
    cs.text(f'ph{i}', 1036 + [0, 190, 420, 650][i], 130, 220, 22, ccol, 13, fontWeight='bold')
for j, (k, label, *_r) in enumerate(CIP_TYPES):
    y = 160 + j * 52
    cs.text(f'pt{j}', 1036, y, 180, 24, label, 15)
    P = CIPP[k]
    cs.value(f'pc{j}', 1226, y, 220, 24, P['ct'], '%.0f °C', 14)
    cs.value(f'pc{j}b', 1306, y, 70, 24, P['cc'], '%.1f %%', 14)
    cs.value(f'pc{j}c', 1376, y, 70, 24, P['ch'], '%.0f min', 14)
    cs.value(f'pa{j}', 1456, y, 80, 24, P['at'], '%.0f °C', 14)
    cs.value(f'pa{j}b', 1536, y, 70, 24, P['ac'], '%.1f %%', 14)
    cs.value(f'pa{j}c', 1606, y, 70, 24, P['ah'], '%.0f min', 14)
    if 'st' in P:
        cs.value(f'ps{j}', 1686, y, 80, 24, P['st'], '%.0f °C', 14)
        cs.value(f'ps{j}c', 1766, y, 80, 24, P['sh'], '%.0f min', 14)
    else:
        cs.text(f'ps{j}', 1686, y, 160, 24, 'not in program', 13, color=MUTED)
cs.value('front', 1036, 372, 400, 22, CIPP['front'], 'front detected above %.0f mS/cm', 12, color=MUTED)
cs.value('rinse', 1440, 372, 430, 22, CIPP['rinse'], 'rinse clean below %.2f mS/cm', 12, color=MUTED)
for k, line in enumerate(['cip1', 'cip2']):
    c = CIP[line]
    x0 = 30 + k * 935
    cs.rect(f'{line}_card', x0, 424, 925, 636)
    cs.text(f'{line}_h', x0 + 16, 430, 600, 26, f'{c["name"]}: {c["label"]}', 16, fontWeight='bold')
    cs.button(f'{line}_fp', x0 + 785, 430, 124, 32, 'Faceplate', pop(f'{line}_faceplate'), size=13)
    cs.text(f'{line}_st', x0 + 16, 466, 300, 34, 'IDLE', 16, align='center', fontWeight='bold', color='#ffffff',
            background=MUTED, bindings={'text': cip_steps_text(c['step']),
                                        'background': mp(v(c['step']), [{'op': '>=', 'v': 1, 'out': DARK}], MUTED)})
    cs.text(f'{line}_o', x0 + 330, 466, 420, 34, '', 18, fontWeight='bold', bindings={'text': names_of(c['obj'], OBJ_NAMES, 'waiting for the next run')})
    cs.value(f'{line}_r', x0 + 760, 470, 150, 26, c['run'], 'run %06.0f', 14, align='right', color=MUTED)
    cs.text(f'{line}_p', x0 + 16, 504, 500, 22, '', 13, color=MUTED, bindings={'text': names_of(c['prog'], TYPE_NAMES, '')})
    steps_bar(cs, f'{line}_steps', x0 + 16, 532, 893, c['step'], CIP_STEPS, h=28, size=11)
    # circuit sketch: supply pump, heater, object, return pump, conductivity, route
    yy = 600
    pump(cs, f'{line}_sp', x0 + 30, yy, c['sp'], f'P-{611 + 10 * k}'.replace('611', '611'))
    exchanger(cs, f'{line}_hx', x0 + 120, yy - 6, 80, 56, f'E-{611 + 10 * k}')
    cs.flow(f'{line}_f1', [[x0 + 74, yy + 22], [x0 + 120, yy + 22]], f'{v(c["sp"])} >= 1', CAUSTIC)
    cs.flow(f'{line}_f2', [[x0 + 200, yy + 22], [x0 + 300, yy + 22]], f'{v(c["sp"])} >= 1', CAUSTIC)
    cs.rect(f'{line}_obj', x0 + 300, yy - 10, 240, 64, fill=BODY, stroke=STROKE, sw=2, radius=6)
    cs.text(f'{line}_objt', x0 + 300, yy - 10, 240, 64, '', 14, align='center', fontWeight='bold', wrap=True,
            bindings={'text': names_of(c['obj'], OBJ_NAMES, 'no object')})
    cs.flow(f'{line}_f3', [[x0 + 540, yy + 22], [x0 + 620, yy + 22]], f'{v(c["rp"])} >= 1', CAUSTIC)
    pump(cs, f'{line}_rp', x0 + 620, yy, c['rp'], f'P-{612 + 10 * k}')
    cs.flow(f'{line}_f4', [[x0 + 664, yy + 22], [x0 + 720, yy + 22]], f'{v(c["rp"])} >= 1', CAUSTIC)
    cs.add(f'{line}_ct', 'shape', x0 + 720, yy + 6, 32, 32, shape='ellipse', fill='#ffffff', stroke=STROKE, strokeWidth=2)
    cs.text(f'{line}_ctt', x0 + 720, yy + 6, 32, 32, 'CT', 11, align='center', fontWeight='bold')
    cs.text(f'{line}_rt', x0 + 760, yy - 4, 155, 52, '', 12, fontWeight='bold', wrap=True,
            bindings={'text': names_of(c['route'], ROUTES, 'Drain')})
    cs.text(f'{line}_rtl', x0 + 760, yy + 46, 155, 18, 'return route', 11, color=MUTED)
    # checks: required vs actual
    y1 = 690
    cs.text(f'{line}_qh', x0 + 16, y1, 300, 22, 'Active phase', 13, fontWeight='bold')
    cs.text(f'{line}_qr', x0 + 330, y1, 160, 22, 'required', 13, color=MUTED, align='right')
    cs.text(f'{line}_qa', x0 + 500, y1, 160, 22, 'actual', 13, color=MUTED, align='right')
    for j, (lab, req, act, fmt) in enumerate([('Return temperature', c['req_t'], c['rt'], '%.1f °C'),
                                              ('Concentration', c['req_c'], c['conc'], '%.2f %%'),
                                              ('Hold (conditions met)', c['req_h'], c['hold_min'], '%.1f min')]):
        y = y1 + 28 + j * 34
        cs.text(f'{line}_q{j}', x0 + 16, y, 300, 30, lab, 15, color=MUTED)
        cs.value(f'{line}_q{j}r', x0 + 330, y, 160, 30, req, fmt, 17, align='right')
        cs.value(f'{line}_q{j}a', x0 + 500, y, 160, 30, act, fmt, 17, align='right', fontWeight='bold',
                 bindings={'color': mp(f'({v(act)} < {v(req)}) && {v(req)} > 0 ? 1 : 0', [{'op': '>=', 'v': 1, 'out': ALARM}], INK)}
                 if j < 2 else {})
    hbar(cs, f'{line}_hb', x0 + 16, y1 + 134, 644, 16, f'{v(c["hold_min"])} / max({v(c["req_h"])}, 0.1)')
    cs.rows_of(f'{line}_kv', x0 + 690, y1, 220, [('Supply', c['st'], '%.1f °C'), ('Flow', c['flow'], '%.1f m³/h'),
                                                ('Pressure', c['pt'], '%.2f bar'), ('Conductivity', c['cond'], '%.1f mS/cm'),
                                                ('Heater valve', c['sv'], '%.0f %%')], size=13, step=30, label_w=100)
    cs.text(f'{line}_lr', x0 + 16, y1 + 166, 160, 28, 'last result', 13, color=MUTED)
    result_text(cs, f'{line}_res', x0 + 130, y1 + 164, 200, 30, c['result'], 14)
    cs.text(f'{line}_lo', x0 + 350, y1 + 164, 310, 30, '', 13, align='center', fontWeight='bold', color='#ffffff',
            background=ALARM, bindings={'visible': expr(f'{v(c["t_low"])} >= 1 || {v(c["c_low"])} >= 1'),
                                        'text': mp(v(c['t_low']), [{'op': '>=', 'v': 1, 'out': 'TEMPERATURE NOT REACHED'}],
                                                   'CONCENTRATION NOT REACHED'),
                                        'blink': expr('1 == 1')})
    trend(cs, f'{line}_tr', x0 + 16, y1 + 204, 893, 160, [c['rt'], c['cond']])
screens.append(cs)

# Refrigeration --------------------------------------------------------------------
rf = Screen('refrigeration', 'Refrigeration')
header(rf, 'Compressors, condenser, receiver, chillers')
rf.rect('sch', 30, 84, 1240, 640)
# LP recirculator and suction header
hvessel(rf, 'lpr', 60, 520, 300, 90, RF['lpr'], fill=AMMONIA, label='LPR-740')
rf.text('lpr_n', 60, 614, 300, 20, 'LPR-740 low-pressure recirculator', 12, align='center', fontWeight='bold')
rf.value('lpr_v', 60, 634, 300, 20, RF['lpr'], 'level %.0f %%', 13, align='center',
         bindings={'color': mp(v(RF['lpr']), [{'op': '>=', 'v': 60, 'out': ALARM}], INK)})
pump(rf, 'p741a', 120, 660, RF['p741a'], 'P-741A')
pump(rf, 'p741b', 230, 660, RF['p741b'], 'P-741B')
rf.line('suct', [[210, 520], [210, 120], [960, 120]], color=STROKE, sw=6)
rf.text('suct_t', 220, 92, 400, 22, 'suction header (wet return from the chillers to LPR-740)', 12, color=MUTED)
for k, c in enumerate(COMP):
    m = COMP[c]
    x0 = 300 + k * 220
    rf.line(f'{c}_s', [[x0 + 90, 120], [x0 + 90, 170]], color=STROKE, sw=4)
    rf.rect(f'{c}_box', x0, 170, 180, 170, fill=BODY, stroke=STROKE, sw=2, radius=6, label=m['name'],
            actions=pop(f'{c}_faceplate'))
    motor(rf, f'{c}_m', x0 + 10, 180, 40, m['run'], m['hp'], actions=pop(f'{c}_faceplate'), label=m['name'])
    rf.text(f'{c}_n', x0 + 58, 180, 120, 22, m['name'], 15, fontWeight='bold')
    rf.text(f'{c}_st', x0 + 58, 202, 120, 18, '', 11, color=MUTED,
            bindings={'text': expr(f'{v(m["hp"])} >= 1 ? "HP CUTOUT" : ({v(m["run"])} >= 1 ? "running" : "standby")')})
    hbar(rf, f'{c}_sl', x0 + 10, 232, 160, 16, f'{v(m["slide"])} / 100')
    rf.value(f'{c}_slv', x0 + 10, 250, 160, 18, m['slide'], 'slide %.0f %%', 12, align='right')
    rf.value(f'{c}_kw', x0 + 10, 270, 160, 18, m['kw'], '%.0f kW', 12, align='right')
    rf.value(f'{c}_dt', x0 + 10, 290, 160, 18, m['disc_tt'], 'discharge %.0f °C', 12, align='right', color=MUTED)
    rf.value(f'{c}_ot', x0 + 10, 310, 160, 18, m['oil_tt'], 'oil %.0f °C', 12, align='right', color=MUTED)
    rf.line(f'{c}_d', [[x0 + 90, 340], [x0 + 90, 380]], color=STROKE, sw=4)
rf.line('disc', [[300, 380], [1000, 380], [1000, 170], [1040, 170]], color=STROKE, sw=6)
rf.text('disc_t', 310, 386, 300, 20, 'discharge header', 12, color=MUTED)
# condenser, receiver
rf.rect('ec720', 1040, 120, 200, 140, fill=BODY, stroke=STROKE, sw=2, radius=6, label='EC-720')
for f in range(3):
    motor(rf, f'ec_fan{f}', 1060 + f * 60, 130, 36, RF['spray'])
rf.text('ec_n', 1040, 176, 200, 20, 'EC-720 evaporative condenser', 12, align='center', fontWeight='bold')
rf.value('ec_fan', 1040, 198, 200, 20, RF['fan'], 'fans %.0f %%', 12, align='center')
rf.text('ec_sp', 1040, 220, 200, 20, '', 12, align='center', fontWeight='bold',
        bindings={'text': mp(v(RF['spray_trip']), [{'op': '>=', 'v': 1, 'out': 'SPRAY PUMP TRIP'}], 'spray pump on'),
                  'color': mp(v(RF['spray_trip']), [{'op': '>=', 'v': 1, 'out': ALARM}], INK)})
rf.value('ec_wb', 1040, 240, 200, 18, RF['wb'], 'wet bulb %.1f °C', 11, align='center', color=MUTED)
rf.line('liq', [[1140, 260], [1140, 300]], color=AMMONIA, sw=5)
hvessel(rf, 'hpr', 1020, 300, 240, 70, RF['hpr'], fill=AMMONIA, label='HPR-730')
rf.text('hpr_n', 1020, 374, 240, 20, 'HPR-730 HP receiver', 12, align='center', fontWeight='bold')
rf.value('hpr_v', 1020, 394, 240, 20, RF['hpr'], 'level %.0f %%', 12, align='center')
rf.line('liq2', [[1260, 335], [1276, 335], [1276, 470], [330, 470], [330, 520]], color=AMMONIA, sw=5)
rf.text('liq_t', 600, 448, 400, 20, 'liquid feed to LPR-740 (expansion)', 12, color=MUTED)
# chillers
rf.line('pumped', [[164, 704], [450, 704], [450, 560], [520, 560]], color=AMMONIA, sw=5)
exchanger(rf, 'e750', 520, 520, 120, 80, 'E-750 ice water', above=True)
exchanger(rf, 'e760', 820, 520, 120, 80, 'E-760 glycol', above=True)
rf.line('pumped2', [[450, 650], [780, 650], [780, 570], [820, 570]], color=AMMONIA, sw=5)
rf.value('iw_s', 520, 606, 290, 22, RF['iw_sup'], 'supply %.2f °C', 15, fontWeight='bold',
         bindings={'color': mp(v(RF['iw_sup']), [{'op': '>=', 'v': 3, 'out': ALARM}], INK)})
rf.value('iw_r', 520, 628, 290, 20, RF['iw_ret'], 'return %.1f °C', 13, color=MUTED)
rf.value('iw_k', 520, 648, 250, 20, RF['iw_kw'], '%.0f kW', 13, color=MUTED, align='right')
rf.value('gl_s', 820, 606, 290, 22, RF['gl_sup'], 'supply %.1f °C', 15, fontWeight='bold')
rf.value('gl_r', 820, 628, 290, 20, RF['gl_ret'], 'return %.1f °C', 13, color=MUTED)
rf.value('gl_k', 820, 648, 250, 20, RF['gl_kw'], '%.0f kW', 13, color=MUTED, align='right')
rf.text('users', 520, 680, 720, 36, 'ice water: pasteuriser cooling, raw milk cooler E-101 · glycol: silo and buffer tank '
        'jackets', 12, color=MUTED, wrap=True)
# values
rf.rect('vals', 1280, 84, 610, 300)
rf.text('vals_h', 1296, 90, 400, 26, 'Pressures and saturation', 16, fontWeight='bold')
rf.rows_of('rv', 1296, 124, 578, [
    ('Suction PT-710', RF['suct_pt'], '%.2f bar'), ('Saturated suction', RF['suct_tt'], '%.1f °C', -3),
    ('Setpoint (sat. suction)', RF_INT['suct_sp'], '%.1f °C'), ('Setpoint as pressure', RF['suct_sp_pt'], '%.2f bar'),
    ('Discharge PT-720', RF['disc_pt'], '%.2f bar', 15), ('Saturated condensing', RF['disc_tt'], '%.1f °C'),
    ('Load / power', RF['load'], '%.0f kW'), ('COP (estimate)', RF['cop'], '%.2f')], size=14, step=30, label_w=330)
rf.add('sp_hit', 'shape', 1296, 184, 578, 60, shape='rect', fill='none', stroke='none', strokeWidth=0,
       label='Suction setpoint', actions=[{'do': 'input', 'tag': RF_INT['suct_sp'], 'min': -20, 'max': 0, 'decimals': 1,
                                           'prompt': 'Saturated suction temperature setpoint (-20 to 0 °C)'}])
# saturation chart: pressure (gauge, linear) against temperature
CX, CY, CW, CH = 1340, 420, 520, 270
T0, T1, P0, P1 = -30.0, 45.0, -1.0, 19.0
rf.rect('pt_card', 1280, 394, 610, 330)
rf.text('pt_h', 1296, 398, 580, 22, 'Ammonia: saturation pressure against temperature', 14, fontWeight='bold')
rf.rect('pt_bg', CX, CY + 10, CW, CH, fill='#ffffff', stroke=STROKE, sw=1, radius=0)
for tt in range(-30, 46, 15):
    x = CX + (tt - T0) / (T1 - T0) * CW
    rf.line(f'pt_gx{tt + 30}', [[x, CY + 10], [x, CY + 10 + CH]], color='#e3e6ea', sw=1)
    rf.text(f'pt_tx{tt + 30}', x - 20, CY + CH + 12, 40, 16, f'{tt}', 10, align='center', color=MUTED)
for pp in range(0, 19, 4):
    y = CY + 10 + CH - (pp - P0) / (P1 - P0) * CH
    rf.line(f'pt_gy{pp}', [[CX, y], [CX + CW, y]], color='#e3e6ea', sw=1)
    rf.text(f'pt_ty{pp}', CX - 40, y - 8, 34, 16, f'{pp}', 10, align='right', color=MUTED)
rf.text('pt_xl', CX, CY + CH + 28, CW, 16, 'saturation temperature, °C', 10, align='center', color=MUTED)
rf.text('pt_yl', 1284, CY - 4, 60, 14, 'bar g', 10, color=MUTED)
curve = [[CX + (tt - T0) / (T1 - T0) * CW, CY + 10 + CH - (p_sat(tt) - P0) / (P1 - P0) * CH]
         for tt in [T0 + i * 1.5 for i in range(int((T1 - T0) / 1.5) + 1)]]
rf.line('pt_curve', curve, color=AMMONIA, sw=3)
hp_y = CY + 10 + CH - (HP_CUT - P0) / (P1 - P0) * CH
rf.add('pt_hp', 'shape', CX, hp_y - 1, CW, 2, shape='line', points=[[0, 1], [CW, 1]], stroke=ALARM, strokeWidth=2, dash='dash')
rf.text('pt_hpt', CX + 4, hp_y - 18, 200, 16, 'HP cutout 16.5 bar', 10, color=ALARM)
for pid, pr, tr, lab in (('pt_s', RF['suct_pt'], RF['suct_tt'], 'suction'), ('pt_d', RF['disc_pt'], RF['disc_tt'], 'condensing')):
    ox = f'({v(tr)} - ({T0})) / {T1 - T0} * {CW}'
    oy = f'0 - ({v(pr)} - ({P0})) / {P1 - P0} * {CH}'
    rf.add(pid, 'shape', CX - 8, CY + 10 + CH - 8, 16, 16, shape='ellipse', fill=DARK, stroke='#ffffff', strokeWidth=2,
           bindings={'offsetX': expr(ox), 'offsetY': expr(oy)})
    rf.text(f'{pid}_t', CX + 10, CY + 10 + CH - 10, 90, 16, lab, 11, fontWeight='bold',
            bindings={'offsetX': expr(ox), 'offsetY': expr(oy)})
for j, r in enumerate([RF['suct_tt'], RF['disc_pt'], RF['iw_sup'], RF['kw']]):
    trend(rf, f'tr{j}', 30 + j * 470, 740, 450, 320, [r])
screens.append(rf)

# NH3 safety -----------------------------------------------------------------------
ns = Screen('nh3', 'NH3 safety')
header(ns, 'Leak detection, ventilation and ESD')
ns.rect('plan', 30, 84, 1100, 640)
ns.text('plan_h', 46, 90, 600, 26, 'Detector locations', 16, fontWeight='bold')
zones = [('z_mr', 60, 130, 520, 330, 'Machine room (compressors, HP receiver)', ['at701', 'at702']),
         ('z_pr', 600, 130, 250, 330, 'Pump room (LPR-740)', ['at703']),
         ('z_pc', 870, 130, 240, 330, 'Process chillers', ['at704']),
         ('z_rf', 60, 480, 1050, 220, 'Roof (evaporative condenser)', ['at705'])]
for pid, x, y, w, h, lab, sens in zones:
    ns.rect(pid, x, y, w, h, fill='#ffffff', stroke=STROKE, sw=1, radius=0)
    ns.text(f'{pid}_t', x + 10, y + 6, w - 20, 22, lab, 13, fontWeight='bold')
    for j, key in enumerate(sens):
        r = NH3[key]
        bx = x + 20 + j * (w // max(1, len(sens)))
        ns.rect(f'{key}_box', bx, y + 50, 200, 110, fill=BODY, stroke=STROKE, sw=1.5, radius=4,
                bindings={'fill': mp(v(r), [{'op': '>=', 'v': NH3_ALARM, 'out': ALARM}, {'op': '>=', 'v': NH3_WARN, 'out': WARN}], BODY),
                          'blink': expr(f'{v(r)} >= {NH3_ALARM}')})
        ns.text(f'{key}_n', bx + 10, y + 56, 180, 22, key.upper().replace('AT', 'AT-'), 15, fontWeight='bold')
        ns.value(f'{key}_v', bx + 10, y + 84, 180, 44, r, '%.0f ppm', 32, align='right', fontWeight='bold')
        ns.text(f'{key}_s', bx + 10, y + 130, 180, 22, '', 12, align='right',
                bindings={'text': mp(v(r), [{'op': '>=', 'v': NH3_ESD, 'out': 'ESD'}, {'op': '>=', 'v': NH3_ALARM, 'out': 'ALARM'},
                                            {'op': '>=', 'v': NH3_WARN, 'out': 'WARNING'}], 'normal')})
motor(ns, 'ef780', 80, 320, 50, NH3S['vent'])
ns.text('ef780_n', 140, 326, 420, 40, 'EF-780 emergency ventilation', 14, fontWeight='bold',
        bindings={'text': mp(v(NH3S['vent']), [{'op': '>=', 'v': 1, 'out': 'EF-780 emergency ventilation RUNNING'}],
                             'EF-780 emergency ventilation off')})
ns.rect('stages', 1140, 84, 750, 640)
ns.text('stages_h', 1156, 90, 600, 26, 'Detection stages', 16, fontWeight='bold')
for j, (lab, txt) in enumerate([('NORMAL', 'All sensors below 25 ppm.'),
                                ('WARNING 25 ppm', 'Local beacon. Check the area with a hand-held detector and breathing protection.'),
                                ('ALARM 150 ppm', 'Emergency ventilation starts. Evacuate the area; call the refrigeration technician.'),
                                ('ESD 300 ppm', 'Compressors and ammonia pumps stop, machine room ventilated. Reset only when every sensor reads below 25 ppm.')]):
    y = 130 + j * 110
    ns.rect(f'stg{j}', 1160, y, 710, 100, fill='#ffffff', stroke=PANEL_LINE, radius=4,
            bindings={'fill': mp(v(NH3S['stage']), [{'op': '==', 'v': j, 'out': [MUTED, WARN, ALARM, ALARM][j]}], '#ffffff')})
    ns.text(f'stg{j}_t', 1176, y + 6, 680, 30, lab, 17, fontWeight='bold',
            bindings={'color': mp(v(NH3S['stage']), [{'op': '==', 'v': j, 'out': '#ffffff'}], INK)})
    ns.text(f'stg{j}_d', 1176, y + 38, 680, 56, txt, 13, wrap=True,
            bindings={'color': mp(v(NH3S['stage']), [{'op': '==', 'v': j, 'out': '#ffffff'}], MUTED)})
ns.text('esd', 1160, 580, 460, 50, 'ESD ACTIVE', 22, align='center', fontWeight='bold', color='#ffffff', background=ALARM,
        bindings={'visible': bind(NH3S['esd']), 'blink': bind(NH3S['esd'])})
ns.button('esd_reset', 1640, 580, 230, 50, 'ESD reset', [{'do': 'write', 'tag': NH3S['reset'], 'mode': 'set', 'confirm': True}])
ns.value('nmax', 1160, 650, 710, 30, NH3S['max'], 'highest sensor %.0f ppm', 18, fontWeight='bold')
for k, (key, label) in enumerate(NH3_SENSORS):
    trend(ns, f'tr{k}', 30 + k * 374, 740, 360, 320, [NH3[key]])
screens.append(ns)

# Alarms and trends ----------------------------------------------------------------
at = Screen('alarms_trends', 'Alarms & trends')
header(at, 'Every alarmed tag, and key trends')
SCREEN_OF = [('ft101', 'receiving'), ('tt101', 'receiving'), ('si10', 'receiving'), ('mx201', 'mixing'),
             ('bt301', 'pasteuriser'), ('fdv', 'pasteuriser'), ('pdt', 'pasteuriser'), ('tt30', 'pasteuriser'),
             ('bt40', 'filling'), ('tk60', 'cip'), ('ibc', 'cip'), ('cip', 'cip'), ('c70', 'refrigeration'),
             ('rf_', 'refrigeration'), ('p722', 'refrigeration'), ('hpr', 'refrigeration'), ('lpr', 'refrigeration'),
             ('iw', 'refrigeration'), ('gl', 'refrigeration'), ('at70', 'nh3'), ('nh3', 'nh3')]
alarmed = [t for t in tags if t.get('alarm')]
cols, tw, th = 8, 226, 48
for j, t in enumerate(alarmed):
    a, r = t['alarm'], ref(t['key'], t['device'])
    crit, warn = [], []
    if a.get('crit'):
        crit.append(f'{v(r)} >= {a["crit"]}')
    if a.get('low_crit') is not None:
        crit.append(f'{v(r)} <= {a["low_crit"]}')
    if a.get('warn'):
        warn.append(f'{v(r)} >= {a["warn"]}')
    if a.get('low_warn') is not None:
        warn.append(f'{v(r)} <= {a["low_warn"]}')
    sev = f'({" || ".join(crit) or "false"}) ? 2 : (({" || ".join(warn) or "false"}) ? 1 : 0)'
    col, row = j % cols, j // cols
    x0, y0 = 30 + col * (tw + 6), 80 + row * (th + 6)
    target = next((sc for pre, sc in SCREEN_OF if t['key'].startswith(pre)), 'utilities')
    target = target if target != 'utilities' else DEV
    at.add(f'an{j}', 'shape', x0, y0, tw, th, shape='rect', stroke=PANEL_LINE, strokeWidth=1, fill='#ffffff',
           blinkFill='#ffffff', label=t['name'], actions=go(target),
           bindings={'fill': mp(sev, [{'op': '>=', 'v': 2, 'out': ALARM}, {'op': '>=', 'v': 1, 'out': WARN}], '#ffffff'),
                     'blink': expr(f'({sev}) >= 2')})
    short = (t['name'].replace(' temperature', ' temp.').replace(' pressure', ' press.')
             .replace(' concentration', ' conc.').replace(' level', ' lvl'))
    at.text(f'an{j}_t', x0 + 6, y0 + 2, tw - 12, 24, short, 12, fontWeight='bold',
            bindings={'color': mp(sev, [{'op': '>=', 'v': 2, 'out': '#ffffff'}], INK)})
    unit = t['unit'].replace('%', '%%')
    fmt = {0: '%.0f', 1: '%.1f', 2: '%.2f'}.get(t['decimals'], '%.3f') + (f' {unit}' if unit else '')
    at.value(f'an{j}_v', x0 + 6, y0 + 24, tw - 12, 20, r, fmt, 12,
             bindings={'color': mp(sev, [{'op': '>=', 'v': 2, 'out': '#ffffff'}], MUTED)})
rows_used = (len(alarmed) + cols - 1) // cols
ty = 80 + rows_used * (th + 6) + 10
trends = [PS['t_hold'], CIP['cip1']['rt'], CIP['cip2']['rt'], RF['suct_tt'], RF['disc_pt'], RF['iw_sup'], NH3S['max'],
          SILOS['si101']['tt']]
trend_h = (1080 - ty - 20) // 2
for j, r in enumerate(trends):
    col, row = j % 4, j // 4
    trend(at, f'trend{j}', 30 + col * 470, ty + row * (trend_h + 10), 450, trend_h, [r])
screens.append(at)


# Popups ---------------------------------------------------------------------------
def close(s, x, y):
    s.button('close', x, y, 120, 40, 'Close', [{'do': 'close'}])


# PS-301 pasteuriser
PSMODE = internal('ps301_mode', 'PS-301 mode (0 auto, 1 manual)', '', 0, 1, path='pasteuriser/ps301/mode', decimals=0)
s = Screen('ps301_faceplate', 'PS-301 faceplate', kind='popup', w=600, h=640, x=660, y=150,
           title='PS-301 pasteuriser: holding temperature and divert', background=PANEL)
controller(s, 'tic', 20, 16, 'TIC-304', PS['t_hold'], PS['tic_sp'], PS['tic_cv'], '%.1f °C', w=260)
s.rows_of('r', 300, 16, 280, [('Divert below', PS['limit'], '%.1f °C'), ('Holding time', PS['hold_s'], '%.1f s'),
                              ('Flow', PS['ft'], '%.2f m³/h')], size=14, step=30, label_w=130)
ps_state_banner(s, 'st', 20, 122, 560, 32, 15)
entry(s, 'ht', 20, 166, 560, 'Holding temperature (recipe value)', RCP['hold_temp'], '%.1f °C', 70, 95, 1)
entry(s, 'hl', 20, 206, 560, 'Legal divert limit (recipe value)', RCP['hold_limit'], '%.1f °C', 70, 95, 1)
entry(s, 'fl', 20, 246, 560, 'Flow (recipe value)', RCP['flow'], '%.1f m³/h', 4, 15, 1)
trend(s, 'tr', 20, 292, 560, 200, [PS['t_hold']])
s.text('dv', 20, 500, 560, 30, 'DIVERTING: product returns to the balance tank', 13, fontWeight='bold', color='#ffffff',
       background=ALARM, align='center', bindings={'visible': expr(PS_DIV), 'blink': expr(PS_DIV)})
mode_buttons(s, 580, PSMODE, None)
close(s, 460, 584)
screens.append(s)

# MX-201 mixer
MXMODE = internal('mx201_mode', 'MX-201 mode (0 auto, 1 manual)', '', 0, 1, path='mixing/mx201/mode', decimals=0)
MXHOLD = internal('mx201_hold_cmd', 'MX-201 hold request', '', 0, 1, path='mixing/mx201/hold', decimals=0)
s = Screen('mx201_faceplate', 'MX-201 faceplate', kind='popup', w=560, h=600, x=680, y=170,
           title='MX-201 mixing tank', background=PANEL)
s.text('st', 20, 12, 330, 32, 'IDLE', 20, fontWeight='bold', bindings={'text': banner_expr(MX['step'], MIX_NAMES)})
s.value('bn', 360, 16, 180, 26, MX['batch'], 'batch %06.0f', 15, align='right', color=MUTED)
s.value('tm', 20, 46, 300, 24, MX['step_min'], '%.1f min in this step', 14, color=MUTED)
s.rows_of('r', 20, 80, 520, [('Level', MX['lt'], '%.0f %%'), ('Temperature', MX['tt'], '%.1f °C'),
                             ('Sugar dosed', MX['sugar'], '%.0f kg'), ('Flavour dosed', MX['flavour'], '%.0f kg')], step=30)
s.text('prog_h', 20, 206, 400, 22, 'Batch steps', 14, fontWeight='bold')
for i, name in enumerate(MIX_NAMES[1:], start=1):
    yy = 230 + (i - 1) * 30
    s.add(f'p{i}', 'shape', 20, yy, 520, 26, shape='rect', stroke=PANEL_LINE, strokeWidth=1, fill='#ffffff',
          bindings={'fill': mp(v(MX['step']), [{'op': '==', 'v': i, 'out': DARK}], '#ffffff')})
    s.text(f'p{i}_t', 30, yy, 360, 26, f'{i}  {name}', 13,
           bindings={'color': mp(v(MX['step']), [{'op': '==', 'v': i, 'out': '#ffffff'}], INK)})
    s.text(f'p{i}_d', 390, yy, 140, 26, f'{dict(MIX_STEPS)[name] // 60} min', 12, align='right',
           bindings={'color': mp(v(MX['step']), [{'op': '==', 'v': i, 'out': '#ffffff'}], MUTED)})
mode_buttons(s, 440, MXMODE, MXHOLD)
close(s, 420, 540)
screens.append(s)

# CIP circuit faceplates
for line in ('cip1', 'cip2'):
    c = CIP[line]
    s = Screen(f'{line}_faceplate', f'{c["name"]} faceplate', kind='popup', w=640, h=720, x=640, y=120,
               title=f'{c["name"]} circuit: {c["label"]}', background=PANEL)
    s.text('st', 20, 12, 330, 34, 'IDLE', 20, fontWeight='bold', bindings={'text': cip_steps_text(c['step'])})
    s.value('rn', 400, 16, 220, 26, c['run'], 'run %06.0f', 15, align='right', color=MUTED)
    s.text('ob', 20, 48, 600, 26, '', 16, bindings={'text': names_of(c['obj'], OBJ_NAMES, 'no run')})
    s.value('tm', 20, 76, 300, 22, c['step_min'], '%.1f min in this phase', 13, color=MUTED)
    s.text('pg', 330, 76, 290, 22, '', 13, color=MUTED, align='right', bindings={'text': names_of(c['prog'], TYPE_NAMES, '')})
    for i, name in enumerate(CIP_STEPS[1:], start=1):
        yy = 106 + (i - 1) * 30
        s.add(f'p{i}', 'shape', 20, yy, 600, 26, shape='rect', stroke=PANEL_LINE, strokeWidth=1, fill='#ffffff',
              bindings={'fill': mp(v(c['step']), [{'op': '==', 'v': i, 'out': DARK}], '#ffffff')})
        s.text(f'p{i}_t', 30, yy, 400, 26, f'{i}  {name}', 13,
               bindings={'color': mp(v(c['step']), [{'op': '==', 'v': i, 'out': '#ffffff'}], INK)})
    s.text('qh', 20, 296, 280, 22, 'Active phase', 13, fontWeight='bold')
    s.text('qr', 300, 296, 150, 22, 'required', 13, color=MUTED, align='right')
    s.text('qa', 460, 296, 160, 22, 'actual', 13, color=MUTED, align='right')
    for j, (lab, req, act, fmt) in enumerate([('Return temperature', c['req_t'], c['rt'], '%.1f °C'),
                                              ('Concentration', c['req_c'], c['conc'], '%.2f %%'),
                                              ('Hold, conditions met', c['req_h'], c['hold_min'], '%.1f min')]):
        y = 322 + j * 32
        s.text(f'q{j}', 20, y, 280, 28, lab, 14, color=MUTED)
        s.value(f'q{j}r', 300, y, 150, 28, req, fmt, 16, align='right')
        s.value(f'q{j}a', 460, y, 160, 28, act, fmt, 16, align='right', fontWeight='bold')
    hbar(s, 'hb', 20, 424, 600, 14, f'{v(c["hold_min"])} / max({v(c["req_h"])}, 0.1)')
    s.rows_of('kv', 20, 448, 600, [('Return conductivity', c['cond'], '%.1f mS/cm'), ('Supply flow', c['flow'], '%.1f m³/h')],
              size=14, step=28, label_w=300)
    s.text('rt', 20, 506, 600, 24, '', 14, fontWeight='bold', bindings={'text': names_of(c['route'], [f'return to: {x}' for x in ROUTES], 'return to: Drain')})
    trend(s, 'tr', 20, 536, 600, 120, [c['rt']])
    s.text('lr', 20, 668, 120, 30, 'last result', 13, color=MUTED)
    result_text(s, 'res', 120, 666, 200, 34, c['result'], 15)
    close(s, 500, 664)
    screens.append(s)

# CIP programs
s = Screen('cip_programs', 'CIP programs', kind='popup', w=1240, h=640, x=340, y=150,
           title='CIP program parameters (per object type)', background=PANEL)
s.text('h', 20, 10, 1200, 26, 'Load a set under Recipes (CIP standard / intensive); adjust single values here. The '
       'simulated runs follow them: temperatures, concentrations and hold times.', 13, color=MUTED, wrap=True)
s.value('num', 20, 40, 600, 28, CIPP['number'], 'CIP set %.0f in use', 17, fontWeight='bold', fontFamily=None)
for col, (k, label, *_r) in enumerate(CIP_TYPES):
    x0 = 20 + col * 302
    P = CIPP[k]
    cm, am, sm = HOLD_MAX[k]
    s.text(f'{k}_h', x0, 80, 290, 26, f'{label} program', 16, fontWeight='bold')
    items = [('ct', 'Caustic °C', '%.0f °C', 50, 95, 0), ('cc', 'Caustic %', '%.2f %%', 0.5, 4, 2),
             ('ch', 'Caustic hold', '%.0f min', 1, cm, 0), ('at', 'Acid °C', '%.0f °C', 40, 90, 0),
             ('ac', 'Acid %', '%.2f %%', 0.3, 3, 2), ('ah', 'Acid hold', '%.0f min', 1, am, 0)]
    if 'st' in P:
        items += [('st', 'Sanitise °C', '%.0f °C', 70, 95, 0), ('sh', 'Sanitise hold', '%.0f min', 1, sm, 0)]
    for j, (key, lab, fmt, lo, hi, dec) in enumerate(items):
        y = 114 + j * 44
        s.text(f'{k}_{key}_l', x0, y, 150, 34, lab, 14, color=MUTED)
        s.rect(f'{k}_{key}_box', x0 + 150, y, 140, 34, fill='#ffffff', stroke=STROKE, sw=1, radius=3, label=f'{label}: {lab}',
               actions=[{'do': 'input', 'tag': P[key], 'min': lo, 'max': hi, 'decimals': dec,
                         'prompt': f'{label} program, {lab} ({lo}-{hi})'}])
        s.value(f'{k}_{key}_v', x0 + 150, y, 132, 34, P[key], fmt, 16, align='right')
    if 'st' not in P:
        s.text(f'{k}_nosan', x0, 114 + 6 * 44, 290, 40, 'No sanitise: silos are sanitised at the next fill.', 12,
               color=MUTED, wrap=True)
entry(s, 'front', 20, 480, 590, 'Chemical front (return conductivity)', CIPP['front'], '%.0f mS/cm', 5, 60, 0)
entry(s, 'rinse', 630, 480, 590, 'Rinse clean below', CIPP['rinse'], '%.2f mS/cm', 0.2, 5, 2)
s.text('note', 20, 530, 1000, 40, 'Durations: each chemical phase runs its hold time plus the heat-up; a phase whose '
       'conditions drop out stops its hold timer, and the run is recorded FAILED.', 12, color=MUTED, wrap=True)
close(s, 1100, 584)
screens.append(s)

# Compressor faceplates
for c in COMP:
    m = COMP[c]
    s = Screen(f'{c}_faceplate', f'{m["name"]} faceplate', kind='popup', w=560, h=620, x=680, y=150,
               title=f'{m["name"]} screw compressor', background=PANEL)
    s.text('st', 20, 12, 520, 34, '', 20, fontWeight='bold',
           bindings={'text': expr(f'{v(m["hp"])} >= 1 ? "HP CUTOUT" : ({v(m["run"])} >= 1 ? "RUNNING" : "STANDBY")'),
                     'color': mp(v(m['hp']), [{'op': '>=', 'v': 1, 'out': ALARM}], INK)})
    hbar(s, 'sl', 20, 56, 520, 22, f'{v(m["slide"])} / 100')
    s.value('slv', 20, 80, 520, 22, m['slide'], 'slide valve %.0f %%', 14, align='right')
    s.rows_of('r', 20, 110, 520, [('Motor power', m['kw'], '%.0f kW'), ('Suction pressure', m['suct'], '%.2f bar'),
                                  ('Discharge pressure', m['disc'], '%.2f bar', 15), ('Discharge temperature', m['disc_tt'], '%.0f °C', 90),
                                  ('Oil temperature', m['oil_tt'], '%.1f °C', 60), ('Oil pressure differential', m['oil_dp'], '%.2f bar'),
                                  ('Run hours', m['hours'], '%.0f h')], size=14, step=30, label_w=300)
    trend(s, 'tr', 20, 330, 520, 160, [m['slide']])
    s.text('hp', 20, 496, 520, 28, 'HIGH-PRESSURE CUTOUT: check the condenser before reset', 13, fontWeight='bold',
           color='#ffffff', background=ALARM, align='center', bindings={'visible': bind(m['hp']), 'blink': bind(m['hp'])})
    mode_buttons(s, 564, m['mode'], None)
    close(s, 420, 564)
    screens.append(s)

# Product recipe
rc = Screen('recipe', 'Recipe', kind='popup', w=640, h=640, x=640, y=130, title='Product recipe', background=PANEL)
rc.text('h', 20, 10, 600, 26, 'Load a product under Recipes; adjust single values here. The simulation follows them.', 13,
        color=MUTED, wrap=True)
rc.text('num', 20, 40, 600, 30, '', 18, fontWeight='bold',
        bindings={'text': names_of(RCP['number'], ['-'] + [p[0] for p in PRODUCTS], 'no product loaded')})
for j, (key, lab, fmt, lo, hi, dec) in enumerate([
        ('flow', 'Pasteuriser flow', '%.1f m³/h', 4, 15, 1),
        ('hold_temp', 'Holding temperature', '%.1f °C', 70, 95, 1),
        ('hold_limit', 'Legal divert limit', '%.1f °C', 70, 95, 1),
        ('hold_s', 'Holding time', '%.0f s', 10, 60, 0),
        ('base', 'Base liquid per batch', '%.0f L', 2000, 9000, 0),
        ('sugar', 'Sugar per batch', '%.0f kg', 0, 900, 0),
        ('flavour', 'Flavour / concentrate per batch', '%.0f kg', 0, 500, 0),
        ('stab', 'Stabiliser per batch', '%.1f kg', 0, 40, 1),
        ('fill_temp', 'Product temperature out', '%.1f °C', 1, 10, 1)]):
    entry(rc, key, 20, 84 + j * 50, 600, lab, RCP[key], fmt, lo, hi, dec)
close(rc, 500, 584)
screens.append(rc)

# Initial values: the first product and the standard CIP set
for t in tags:
    if t['device'] != 'internal':
        continue
    if t['key'] in DEFAULTS and 'base' not in t:
        t['base'] = float(DEFAULTS[t['key']])
    if t['key'] in ('rcp_number', 'cip_program_set'):
        t['base'] = 1.0


# 3D plant ---------------------------------------------------------------------
# Metres; x east, z south (the camera looks north). Product runs left to right
# along the back row: tanker bay and silos, mixing, pasteuriser, buffer tanks
# and filler. In front: utilities, the CIP station and the ammonia plant.
def any_of(conds):
    return ' || '.join(f'({c})' for c in conds)


def st(run=None, trip=None, on=None):
    return s3.state_of(run, trip, on)


def is_(r, n):
    return f'{v(r)} == {n}'


sc = s3.Scene3D(SCENE, '3D plant', 'Liquid-food plant · Line 1 · 3D', devices=[DEV, 'internal'], overview=DEV,
                camera={'pos': [6, 40, 52], 'target': [2, 1, 2]})
sc.area('receiving', 'Receiving & silos', -23, -3, 16, 16, screen='receiving', subtitle='tanker bay, SI-101 to SI-103',
        camera={'pos': [-17, 15, 16], 'target': [-23, 4, -3]})
sc.area('mixing', 'Mixing', -9, -3, 9, 12, screen='mixing', subtitle='MX-201', camera={'pos': [-5, 9, 9], 'target': [-9, 2.5, -3]})
sc.area('pasteuriser', 'Pasteuriser', 4.5, -3, 14, 12, screen='pasteuriser', subtitle='PS-301, H-301, FDV-301',
        camera={'pos': [9, 8, 8], 'target': [5, 1.2, -3]})
sc.area('filling', 'Buffer & filling', 21.5, -3, 15, 12, screen='filling', subtitle='BT-401, BT-402, F-501',
        camera={'pos': [26, 10, 10], 'target': [22, 2, -3]})
sc.area('cip', 'CIP station', -8, 12.5, 16, 9, screen='cip', subtitle='TK-601 to TK-604, CIP-1, CIP-2',
        camera={'pos': [-4, 10, 24], 'target': [-7, 1.5, 12]})
sc.area('refrigeration', 'Ammonia refrigeration', 18, 12, 24, 12, screen='refrigeration', subtitle='C-701 to C-703, EC-720, receivers',
        camera={'pos': [22, 13, 27], 'target': [18, 1.5, 11]})
sc.area('utilities', 'Utilities', -24, 12.5, 10, 9, subtitle='steam, air', camera={'pos': [-20, 8, 22], 'target': [-24, 1.2, 12.5]})

MILK_C = s3.MILK
# Receiving
rx_on = f"{v(RX['p101'])} > 0"
sc.model('tanker', 'vessel_h', -26, 3.6, 9, 2.4, 3.2, minor=True, label='Tanker bay', lamp=False, bindings={'state': st(RX['p101'])})
sc.model('p101', 'pump', -21.5, 4.2, 1.6, 0.7, minor=True, label='P-101', sensors=[RX['p101']], bindings={'state': st(RX['p101']),
         'value': s3.bind(RX['ft101'])}, format='%.1f m³/h')
sc.model('e101', 'plate_exchanger', -18.8, 4.2, 1.8, 0.7, 1.5, minor=True, label='E-101 cooler', sensors=[RX['tt101']],
         bindings={'value': s3.bind(RX['tt101'])}, format='%.1f °C')
sc.pipe('rx_in', [[-21.5, 0.5, 2.3], [-23.2, 0.5, 2.3], [-23.2, 0.5, 4.2], [-22.3, 0.5, 4.2]], flow=s3.expr(rx_on), color=MILK_C, size=0.1)
sc.pipe('rx_cool', [[-20.7, 0.8, 4.2], [-19.7, 0.8, 4.2]], flow=s3.expr(rx_on), color=MILK_C, size=0.1)
SILO_NAMES = [n for n in SILO_STATES]
for i, (u, sl) in enumerate(SILOS.items()):
    x = -27 + i * 4.4
    nm = f'SI-10{i + 1}'
    state = v(sl['state'])
    sc.model(u, 'silo', x, -6, 3.6, 3.6, 11, label=nm, sensors=[sl['lt'], sl['tt']], agitator=True,
             bindings={'level': s3.bind(sl['lt']), 'value': s3.bind(sl['tt']),
                       'value2': s3.names_of(sl['state'], SILO_NAMES, 'Empty'),
                       'state': s3.expr(f'{state} > 0 && {v(sl["agit"])} > 0 ? "running" : "stopped"')},
             format='%.1f °C', color=MILK_C)
    sc.pipe(f'{u}_in', [[-17.8, 0.9, 4.2], [-16.8, 0.9, 4.2], [-16.8, 9.8 - i * 0.3, 4.2], [-16.8, 9.8 - i * 0.3, -6 + 0.6],
                        [x + 0.8, 9.8 - i * 0.3, -6 + 0.6], [x + 0.8, 9.6 - i * 0.3, -6 + 0.6]], size=0.09,
            flow=s3.expr(f"{rx_on} && {v(RX['target'])} == {i + 1}"), color=MILK_C)
    sc.pipe(f'{u}_out', [[x, 1.4, -6], [x, 0.5, -6], [x, 0.5, -1.2]], size=0.1, flow=s3.expr(f'{state} == 3'), color=MILK_C)
sc.pipe('silo_hdr', [[-27, 0.5, -1.2], [-11.2, 0.5, -1.2], [-11.2, 0.5, -3.2]],
        flow=s3.expr(any_of(f"{v(sl['state'])} == 3" for sl in SILOS.values())), color=MILK_C)
# Mixing
mx_pop = s3.popup('mx201_faceplate')
mstep = v(MX['step'])
sc.model('mx201', 'tank', -8, -4, 3.6, 3.6, 6.5, label='MX-201', bottom='cone', legs=True, agitator=True,
         sensors=[MX['lt'], MX['tt']], actions=mx_pop,
         bindings={'level': s3.bind(MX['lt']), 'state': s3.expr(f'{mstep} > 0 && {v(MX["agit"])} > 0 ? "running" : "stopped"'),
                   'value': s3.names_of(MX['step'], MIX_NAMES, 'Idle'), 'value2': s3.bind(MX['tt'])},
         format2='%.1f °C', color='#e6d9b8')
sc.model('sc201', 'box', -11, -7.5, 1.6, 1.6, 2.6, minor=True, label='SC-201 powder', sensors=[MX['feeder']],
         bindings={'state': st(MX['feeder'])})
sc.model('p201', 'pump', -5.5, 0.8, 1.6, 0.7, minor=True, label='P-201', sensors=[MX['p201']], bindings={'state': st(MX['p201'])})
sc.pipe('powder', [[-11, 2.6, -7.5], [-11, 3.2, -7.5], [-9.2, 3.2, -7.5], [-9.2, 3.2, -4.8], [-8.6, 6.6, -4.8]], size=0.14,
        flow=s3.expr(f"{v(MX['feeder'])} > 0"), color='#e8e2cf')
sc.pipe('mx_out', [[-8, 1.0, -4], [-8, 0.5, -4], [-8, 0.5, 0.8], [-6.3, 0.5, 0.8]], flow=s3.expr(f"{v(MX['p201'])} > 0"),
        color='#e6d9b8')
# Pasteuriser
ps_pop = s3.popup('ps301_faceplate')
ps = v(PS['state'])
sc.model('bt301', 'tank', 0.5, -3, 1.8, 1.8, 2.8, minor=True, label='BT-301', bottom='cone', legs=True, sensors=[PS['bt']],
         bindings={'level': s3.bind(PS['bt']), 'value': s3.bind(PS['bt'])}, format='%.0f %%', color='#e6d9b8')
sc.model('ps301', 'plate_exchanger', 5.5, -3, 4.4, 1.3, 2.3, label='PS-301 pasteuriser', count=44,
         sensors=[PS['t_hold'], PS['fdv'], PS['pdt']], actions=ps_pop,
         bindings={'state': s3.expr(f'{ps} == 3 ? "fault" : ({ps} > 0 ? "running" : "stopped")'),
                   'value': s3.bind(PS['t_hold']), 'value2': s3.names_of(PS['state'], PS_STATES, 'Stopped')},
         format='%.1f °C')
sc.model('h301', 'compressor', 10, -6, 2.6, 1.4, 1.6, label='H-301 homogeniser', sensors=[PS['hom_run']], actions=ps_pop,
         bindings={'state': st(PS['hom_run']), 'value': s3.bind(PS['hom_pt'])}, format='%.0f bar')
sc.model('fdv301', 'box', 10.5, 0.6, 0.6, 0.6, 1.6, minor=True, label='FDV-301', sensors=[PS['fdv']], actions=ps_pop,
         bindings={'state': s3.expr(f"{v(PS['fdv'])} > 0 ? \"fault\" : \"running\""),
                   'value': s3.mp(v(PS['fdv']), [{'op': '>=', 'v': 1, 'out': 'DIVERT'}], 'FORWARD')})
ps_on = f'{ps} >= 1 && {ps} <= 3'
sc.pipe('to_bt301', [[-4.7, 0.5, 0.8], [0.5, 0.5, 0.8], [0.5, 0.5, -2.2], [0.5, 0.9, -2.2]], flow=s3.expr(f"{v(MX['p201'])} > 0"),
        color='#e6d9b8')
sc.pipe('to_ps', [[0.5, 0.6, -3.7], [0.5, 0.6, -4.5], [3, 0.6, -4.5], [3, 1.2, -3.0], [3.2, 1.2, -3.0]],
        flow=s3.expr(ps_on), color='#e6d9b8')
# Holding tube: a serpentine beside the pasteuriser
hold = [[7.8, 1.6, -3.0], [8.4, 1.6, -3.0]]
for k in range(4):
    zz = -1.0 if k % 2 == 0 else -2.2
    hold += [[8.4 + k * 0.5, 1.6, zz], [8.9 + k * 0.5, 1.6, zz]]
hold += [[10.5, 1.6, -1.0], [10.5, 1.6, 0.3]]
sc.pipe('holding_tube', hold, size=0.09, flow=s3.expr(ps_on), color='#e8d9a8')
sc.pipe('divert', [[10.2, 1.2, 0.6], [9.5, 0.4, 0.6], [1.6, 0.4, 0.6], [1.6, 0.4, -2.4]], size=0.08,
        flow=s3.expr(f"{v(PS['fdv'])} > 0"), color='#d5a35e')
sc.pipe('forward', [[10.8, 1.2, 0.6], [16, 1.2, 0.6], [16, 1.2, -1.8], [17.5, 1.2, -1.8]], size=0.1,
        flow=s3.expr(f"{v(PS['fwd'])} > 1"), color=MILK_C)
# Buffer tanks and filler
for i, key in enumerate(['bt401', 'bt402']):
    x = 18.5 + i * 4
    sc.model(key, 'tank', x, -5.5, 3, 3, 6, label=key.upper().replace('BT', 'BT-'), bottom='cone', legs=True,
             sensors=[FL[f'{key}_lt'], FL[f'{key}_tt']],
             bindings={'level': s3.bind(FL[f'{key}_lt']), 'value': s3.bind(FL[f'{key}_lt']), 'value2': s3.bind(FL[f'{key}_tt'])},
             format='%.0f %%', format2='%.1f °C', color=MILK_C)
    sc.pipe(f'{key}_out', [[x, 1.2, -5.5], [x, 0.5, -5.5], [x, 0.5, 1.6], [26, 0.5, 1.6]], size=0.09,
            flow=s3.expr(f"{v(FL['run'])} > 0"), color=MILK_C)
sc.pipe('to_buffers', [[17.5, 1.2, -1.8], [17.5, 6.6, -1.8], [17.5, 6.6, -5.0], [22.5, 6.6, -5.0]], size=0.1,
        flow=s3.expr(f"{v(PS['fwd'])} > 1"), color=MILK_C)
sc.model('f501', 'filler', 28, -2, 3.6, 3.6, 2.8, label='F-501 filler', sensors=[FL['run']],
         bindings={'state': st(FL['run']), 'value': s3.bind(FL['speed']), 'value2': s3.bind(FL['bottles'])},
         format='%.0f /h', format2='%.0f bottles', color='#f4f1e8')
# CIP station
for i, (key, name, col) in enumerate([('tk601', 'TK-601 caustic', s3.CAUSTIC), ('tk602', 'TK-602 acid', s3.ACID),
                                      ('tk603', 'TK-603 hot water', s3.WATER), ('tk604', 'TK-604 recovered', s3.WATER)]):
    x = -13.5 + i * 2.8
    sens = [ST[f'{key}_lt']] + ([ST[f'{key}_tt']] if f'{key}_tt' in ST else [])
    sc.model(key, 'tank', x, 10.5, 2.2, 2.2, 4.2, label=name, sensors=sens,
             bindings={'level': s3.bind(ST[f'{key}_lt']), 'value': s3.bind(ST[f'{key}_lt'])}, format='%.0f %%', color=col)
for i, (line, n) in enumerate([('cip1', 1), ('cip2', 2)]):
    c = CIP[line]
    z = 10 + i * 3.6
    step = v(c['step'])
    sc.model(f'{line}_skid', 'cabinet', -2, z, 2.6, 1.2, 2.1, label=f'CIP-{n}', sensors=[c['t_low'], c['c_low'], c['result']],
             actions=s3.popup(f'{line}_faceplate'),
             bindings={'state': s3.expr(f'{step} > 0 ? "running" : "stopped"'),
                       'value': s3.names_of(c['step'], CIP_STEPS, 'Idle'), 'value2': s3.bind(c['rt'])},
             format2='return %.1f °C')
    sc.model(f'{line}_sp', 'pump', 1.6, z, 1.6, 0.7, minor=True, label=f'P-6{n}1', sensors=[c['sp']], bindings={'state': st(c['sp'])})
    sc.pipe(f'{line}_supply', [[2.4, 0.9, z], [3.4, 0.9, z], [3.4, 4.5 + i * 0.4, z], [3.4, 4.5 + i * 0.4, 2.2 + i * 0.4],
                               [(-8 if n == 1 else 5.5), 4.5 + i * 0.4, 2.2 + i * 0.4]],
            size=0.1, flow=s3.expr(f"{v(c['sp'])} > 0"), color=s3.WATER,
            # The fluid in the line follows the phase: caustic, acid, else water.
            color_binding=s3.mp(step, [{'op': '==', 'v': 2, 'out': s3.CAUSTIC}, {'op': '==', 'v': 4, 'out': s3.ACID}], s3.WATER))
sc.pipe('cip_tanks', [[-13.5, 0.4, 11.8], [-13.5, 0.4, 12.3], [-4.6, 0.4, 12.3]], size=0.12,
        flow=s3.expr(any_of(f"{v(CIP[l]['sp'])} > 0" for l in CIP)), color=s3.WATER)
# Ammonia refrigeration
for k, c in enumerate(['c701', 'c702', 'c703']):
    cp = COMP[c]
    sc.model(c, 'compressor', 10 + k * 4.2, 11.5, 3.6, 1.8, 2.2, label=c.upper().replace('C', 'C-'),
             sensors=[cp['disc_tt'], cp['oil_tt'], cp['hp']], actions=s3.popup(f'{c}_faceplate'),
             bindings={'state': st(cp['run'], cp['hp']), 'value': s3.bind(cp['kw']), 'value2': s3.bind(cp['slide'])},
             format='%.0f kW', format2='slide %.0f %%')
sc.model('hpr730', 'vessel_h', 24, 10, 4.2, 1.5, 1.9, minor=True, label='HPR-730', sensors=[RF['hpr']],
         bindings={'level': s3.bind(RF['hpr']), 'value': s3.bind(RF['hpr'])}, format='%.0f %%', color=s3.NH3, lamp=False)
sc.model('lpr740', 'vessel_h', 24, 13.5, 4.6, 1.7, 2.1, minor=True, label='LPR-740', sensors=[RF['lpr']],
         bindings={'level': s3.bind(RF['lpr']), 'value': s3.bind(RF['lpr'])}, format='%.0f %%', color=s3.NH3, lamp=False)
sc.model('p741a', 'pump', 27.6, 12.6, 1.4, 0.6, minor=True, label='P-741A', sensors=[RF['p741a']], bindings={'state': st(RF['p741a'])})
sc.model('p741b', 'pump', 27.6, 14.4, 1.4, 0.6, minor=True, label='P-741B', sensors=[RF['p741b']], bindings={'state': st(RF['p741b'])})
sc.model('ec720', 'condenser', 15.5, 7.6, 8, 2.6, 4, label='EC-720 condenser', count=3, sensors=[RF['disc_pt'], RF['spray_trip']],
         bindings={'state': st(RF['spray'], RF['spray_trip']), 'value': s3.bind(RF['disc_tt'])}, format='cond. %.1f °C')
sc.model('e750', 'plate_exchanger', 24, 16.8, 2.6, 0.9, 2, minor=True, label='E-750 ice water', sensors=[RF['iw_sup']],
         bindings={'state': st(RF['on']), 'value': s3.bind(RF['iw_sup'])}, format='%.1f °C')
rf_on = f"{v(RF['on'])} > 0"
sc.pipe('hot_gas', [[10, 2.3, 10.6], [10, 4.6, 10.6], [10, 4.6, 7.6], [11.3, 4.6, 7.6]], size=0.16, flow=s3.expr(rf_on), color=s3.VAPOUR)
sc.pipe('suction', [[18.4, 2.3, 11.5], [18.4, 3.0, 11.5], [21.4, 3.0, 11.5], [21.4, 3.0, 13.5]], size=0.16, flow=s3.expr(rf_on), color=s3.NH3)
sc.pipe('liquid', [[19.7, 0.6, 7.6], [20.6, 0.6, 7.6], [20.6, 0.6, 10], [21.8, 0.6, 10]], size=0.08, flow=s3.expr(rf_on), color=s3.NH3)
sc.pipe('pumped', [[28.3, 0.6, 12.6], [29.3, 0.6, 12.6], [29.3, 0.6, 16.8], [25.4, 0.6, 16.8]], size=0.08,
        flow=s3.expr(f"{v(RF['p741a'])} > 0 || {v(RF['p741b'])} > 0"), color=s3.NH3)
sc.pipe('ice_water', [[25.4, 1.4, 16.8], [31.5, 1.4, 16.8], [31.5, 4.6, 16.8], [31.5, 4.6, -9.5], [4.6, 4.6, -9.5], [4.6, 4.6, -3.8], [4.6, 2.4, -3.8]],
        size=0.12, flow=s3.expr(rf_on), color=s3.CHILLED)
NH3_AT = {'at701': (14.2, 9.4), 'at702': (24, 8.6), 'at703': (26.5, 15.6), 'at704': (25.6, 17.6), 'at705': (11, 6.2)}
for k, (x, z) in NH3_AT.items():
    sc.model(k, 'box', x, z, 0.3, 0.2, 0.45, elev=1.8, minor=True, label=k.upper().replace('AT', 'AT-'), sensors=[NH3[k]],
             bindings={'value': s3.bind(NH3[k])}, format='%.0f ppm')
sc.model('ef780', 'condenser', 30, 9.5, 1.6, 1.6, 1.4, elev=0, minor=True, label='EF-780 vent', count=1, sensors=[NH3S['esd']],
         bindings={'state': st(NH3S['vent'], NH3S['esd'])})
# Utilities
sc.model('b901', 'boiler', -25.5, 11.5, 6, 2.4, 2.8, label='B-901 steam', sensors=[UT['steam_pt']],
         bindings={'state': s3.expr(f"{v(UT['steam_tph'])} > 0.1 ? \"running\" : \"stopped\""), 'value': s3.bind(UT['steam_pt']),
                   'value2': s3.bind(UT['steam_tph'])}, format='%.1f bar', format2='%.2f t/h')
sc.model('ac903', 'compressor', -22, 15, 2.6, 1.4, 1.7, minor=True, label='AC-903 air', sensors=[UT['air']],
         bindings={'state': s3.expr(f"{v(UT['air'])} > 5 ? \"running\" : \"stopped\""), 'value': s3.bind(UT['air'])}, format='%.2f bar')
sc.pipe('steam_hdr', [[-23, 3.2, 11.5], [-23, 6.0, 11.5], [-23, 6.0, 7.5], [-31, 6.0, 7.5], [-31, 6.0, -10.2], [6.6, 6.0, -10.2], [6.6, 6.0, -3.8], [6.6, 2.4, -3.8]],
        size=0.16, flow=s3.expr(f"{v(UT['steam_tph'])} > 0.1"), color=s3.STEAM)
sc.kpi('k_fill', 'Filling', FL['speed'], '/h', '%.0f')
sc.kpi('k_hold', 'Holding tube', PS['t_hold'], '°C', '%.1f')
sc.kpi('k_cop', 'Refrigeration COP', RF['cop'], '', '%.2f')
sc.kpi('k_nh3', 'NH3 highest', NH3S['max'], 'ppm', '%.0f')
sc.kpi('k_power', 'Plant power', UT['kw'], 'kW', '%.0f')

doc = {
    'format': 'voltrus-project/1',
    'modbus_devices': [{
        'id': DEV, 'name': 'Plant PLC (simulated)', 'ip': '127.0.0.1', 'port': 502, 'unit_id': 1,
        'interval_ms': 1000, 'endianness': 'big', 'enabled': True, 'registers': registers,
    }],
    'sim_profiles': [{'name': SIM, 'data_type': 'registers', 'config': sim}],
    'tags': tags,
    'screens': [s.doc() for s in screens] + [sc.doc(Screen.count + 1)],
    'recipes': [{'name': nm, 'category': 'Products', 'device_id': 'internal', 'version': 1,
                 'description': desc, 'values': {**vals, 'rcp_number': num_}} for nm, num_, desc, vals in PRODUCTS]
    + [{'name': nm, 'category': 'CIP programs', 'device_id': 'internal', 'version': 1,
        'description': desc, 'values': {**vals, 'cip_program_set': num_}} for nm, num_, desc, vals in CIP_PROGRAMS],
}

HEADER = """\
# Voltrus industry template: liquid-food plant with CIP and ammonia refrigeration (docs/templates.md).
# Generated by templates/tools/liquid_food.py; edit the generator, not this file.
# Equipment, tag names, screens and figures are invented from general industry
# knowledge. The plant is simulated (device `food`, simulation profile
# `liquid-food`); the product recipe and the CIP program set move the simulation.
"""


class NoAliases(yaml.SafeDumper):
    """Write a shared value out each time (no &anchors in the project file)."""

    def ignore_aliases(self, data):
        return True


for d_ in doc['screens']:
    if d_['id'] in AREA_3D:
        s3.link_2d(d_, SCENE, AREA_3D[d_['id']])

if __name__ == '__main__':
    args = [a for a in sys.argv[1:] if not a.startswith('--shift')]
    out = args[0] if args else OUT
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with open(out, 'w') as fh:
        fh.write(HEADER)
        yaml.dump(doc, fh, Dumper=NoAliases, sort_keys=False, allow_unicode=True, width=140, default_flow_style=None)
    n_rows = sum(len(s.rows) for s in screens)
    n_alarms = sum(1 for t in tags if t.get('alarm'))
    print(f'{out}: {len(tags)} tags ({n_alarms} alarmed), {len(registers)} registers, {len(screens)} screens, '
          f'{n_rows} parts')
