#!/usr/bin/env python3
"""Generate templates/physical-refinery/project.yaml.

An original Voltrus industry template: a generic continuous edible-oil
physical refinery (crude receiving and day tank, acid degumming, bleaching
under vacuum, two leaf filters and a polishing filter, a packed-column
deodoriser/deacidifier with heat recovery and a thermal-oil final heater,
an ice-condensing vacuum system, a fatty-acid distillate scrubber, RBD oil
cooling and storage, utilities). Equipment names, tag keys, screens and
numbers are invented from general process knowledge (docs/templates.md).

Run from the repository root:  python3 templates/tools/physical_refinery.py
Needs PyYAML.
"""
import json
import os
import re
import sys

import yaml

import scene3d as s3

OUT = os.path.join(os.path.dirname(__file__), '..', 'physical-refinery', 'project.yaml')

DEV = 'refinery'             # the Modbus device (simulated) and the overview screen
SIM = 'physical-refinery'    # simulation profile
EPOCH = 1796083200           # 2026-12-01 00:00 UTC, the reference of counts and meters

# Leaf filter cycle (seconds). Time-compressed: a real filtration runs for
# hours; here a cycle takes 40 minutes and the two filters alternate, so one
# is always filtering.
LF_STEPS = [
    ('Fill', 120),
    ('Precoat & recirculation', 180),
    ('Filtration', 1200),
    ('Cake drying (steam blow)', 300),
    ('Cake discharge', 180),
    ('Standby', 420),
]
LF_T = sum(d for _, d in LF_STEPS)            # 2400 s
LF_FILTER_START = sum(d for _, d in LF_STEPS[:2])
assert LF_T == 2 * (LF_STEPS[2][1])           # A filters while B is away, and back
# Ice condensers: condensing, defrosting, cooling down; A and B alternate.
IC_STEPS = [('Condensing', 1800), ('Defrosting', 1200), ('Cooling down', 600)]
IC_T = sum(d for _, d in IC_STEPS)            # 3600 s
VAC_T = 10800                                 # a vacuum upset every 3 hours (alarm demo)
HOT_T = 14400                                 # a heater overshoot every 4 hours (alarm demo)

STAGE = '#dcdfe3'
PANEL = '#eceef1'
PANEL_LINE = '#c4c9cf'
STROKE = '#4a5059'
PIPE = '#9aa1a9'
BODY = '#f5f6f8'
DARK = '#4a5059'
MUTED = '#5b636e'
INK = '#1f2328'
CRUDE = '#a8874a'      # muted product colours (ISA-101: colour sparingly)
OIL = '#c9ab5a'
RBD = '#e2cf86'
FAD = '#b9a27a'
EARTH = '#c8c0ae'
STEAM = '#b7bec7'
WATER = '#7d9bbf'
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
        # a heartbeat, so a flat value still has samples for the shift reports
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


def internal(key, name, unit, lo, hi, *, path, decimals=1):
    tags.append({'key': key, 'device': 'internal', 'name': name, 'unit': unit, 'min': float(lo), 'max': float(hi),
                 'decimals': decimals, 'source_type': 'internal', 'path': f'{DEV}/{path}',
                 'write': {'writable': True, 'min': float(lo), 'max': float(hi)}})
    return ref(key, 'internal')


def seq(segments, phase=0, **extra):
    return {'wave': 'sequence', 'segments': segments, 'phase': phase, **extra}


def sine(center, amplitude, period, phase=0, **extra):
    return {'wave': 'sinusoidal', 'center': center, 'amplitude': amplitude, 'period_sec': period, 'phase': phase,
            **extra}


def const(value, **extra):
    return {'wave': 'constant', 'value': value, **extra}


def steps_of(program, values):
    """Segments that hold one value per step of `program` ([(name, s)])."""
    return [[d, v, v] for (_, d), v in zip(program, values)]


# Recipe values (internal tags) the simulation follows: a recipe loaded under
# Recipes, or a setpoint typed on a faceplate, moves the simulated plant.
def rv(key, default):
    return {'tag': f'internal/{key}', 'or': default}


def ex(e, _hint=None):
    """A number computed from recipe tags (`{feed}` etc. are filled in); its
    default (`or`) is the expression at the first recipe's values."""
    names = {'feed': 'rcp_feed_tph', 'ffa': 'rcp_ffa_in', 'acid': 'rcp_acid_pct', 'be': 'rcp_be_pct',
             'bt': 'rcp_bleach_temp', 'dt': 'rcp_deo_temp', 'strip': 'rcp_strip_pct', 'citric': 'rcp_citric_ppm'}
    py = e
    for short, key in names.items():
        e = e.replace('{' + short + '}', '{internal/' + key + '}')
        py = py.replace('{' + short + '}', repr(DEFAULTS[key]))
    value = eval(py, {'__builtins__': {}}, {'clamp': lambda x, lo, hi: max(lo, min(hi, x))})
    return {'expr': e, 'or': round(float(value), 6)}


# Default grade (recipe 1, crude palm oil): the numbers a plant shows before
# any recipe is loaded.
FEED, FFA_IN, ACID, BE, BT, DT, STRIP, CITRIC = 25.0, 4.0, 0.06, 1.2, 105.0, 262.0, 1.2, 50.0
DEFAULTS = {'rcp_feed_tph': FEED, 'rcp_ffa_in': FFA_IN, 'rcp_acid_pct': ACID, 'rcp_be_pct': BE,
            'rcp_bleach_temp': BT, 'rcp_deo_temp': DT, 'rcp_strip_pct': STRIP, 'rcp_citric_ppm': CITRIC}
LOSS = '({ffa} * 1.1 + 0.55)'                 # refining loss, % of feed
RBD_TPH = f'{{feed}} * (1 - {LOSS} / 100)'
FAD_KGH = '{feed} * {ffa} * 10.8'
STEAM_TPH = '{feed} * {strip} / 100 + 2.35'    # stripping + ejectors + heaters
HEAT_KW = '{feed} * ({dt} - 236) * 0.75'       # final heater duty

# Area 100: crude receiving and day tank -------------------------------------------
A = 'receiving'
CR = dict(
    tk101_lt=tag('tk101_lt', 'TK-101 crude storage level', '%', 0, 100, path=f'{A}/tk101/level', history=0.2,
                 sim_spec=seq([[14400, 71, 58], [3600, 58, 71]], 0, noise=0.05),
                 alarm={'warn': 92.0, 'low_warn': 10.0, 'deadband': 1.0,
                        'action': 'Crude storage at its limit: stop the receiving pump or switch the tank.'}),
    tk101_tt=tag('tk101_tt', 'TK-101 crude temperature', '°C', 0, 100, path=f'{A}/tk101/temperature', history=0.2,
                 sim_spec=sine(50, 0.6, 5400)),
    tk102_lt=tag('tk102_lt', 'TK-102 crude storage level', '%', 0, 100, path=f'{A}/tk102/level', history=0.2,
                 sim_spec=seq([[18000, 34, 36]], 0, noise=0.05),
                 alarm={'warn': 92.0, 'low_warn': 10.0, 'deadband': 1.0,
                        'action': 'Crude storage at its limit: stop the receiving pump or switch the tank.'}),
    tk102_tt=tag('tk102_tt', 'TK-102 crude temperature', '°C', 0, 100, path=f'{A}/tk102/temperature', history=0.2,
                 sim_spec=sine(48, 0.5, 6000)),
    tk111_lt=tag('tk111_lt', 'TK-111 crude day tank level', '%', 0, 100, path=f'{A}/tk111/level', history=0.2,
                 sim_spec=seq([[3000, 78, 42], [600, 42, 78]], 0, noise=0.1),
                 alarm={'warn': 90.0, 'crit': 95.0, 'low_warn': 25.0, 'low_crit': 12.0, 'deadband': 1.0,
                        'action': 'Day tank low: start a transfer from TK-101/TK-102 before the feed pump loses suction.'}),
    tk111_tt=tag('tk111_tt', 'TK-111 crude temperature', '°C', 0, 100, path=f'{A}/tk111/temperature', history=0.2,
                 sim_spec=sine(55, 0.8, 1800),
                 alarm={'low_warn': 45.0, 'deadband': 0.5,
                        'action': 'Crude too cold to pump well: check the tank heating coil.'}),
    p110_run=tag('p110_run', 'P-110 crude transfer pump running', '', 0, 1, path=f'{A}/p110/run', bool_=True,
                 sim_spec=seq([[3000, 0, 0], [600, 1, 1]], 0)),
    p111_run=tag('p111_run', 'P-111 crude feed pump running', '', 0, 1, path=f'{A}/p111/run', bool_=True,
                 sim_spec=const(1)),
    p111_trip=tag('p111_trip', 'P-111 crude feed pump trip', '', 0, 1, path=f'{A}/p111/trip', bool_=True,
                  sim_spec=const(0),
                  alarm={'crit': 1.0, 'action': 'Feed lost: the deodoriser runs dry. Start the standby pump P-111B and check the strainer.'}),
    fic111_pv=tag('fic111_pv', 'FIC-111 crude feed flow', 't/h', 0, 40, path=f'{A}/fic111/pv', history=0.1,
                  sim_spec=sine(rv('rcp_feed_tph', FEED), 0.25, 900, noise=0.08),
                  alarm={'low_warn': 12.0, 'deadband': 0.5, 'on_delay_secs': 10,
                         'action': 'Feed far below the setpoint: check P-111, the day tank level and the flow valve.'}),
    fic111_sp=tag('fic111_sp', 'FIC-111 crude feed setpoint', 't/h', 0, 40, path=f'{A}/fic111/sp', history=0.1,
                  sim_spec=const(rv('rcp_feed_tph', FEED))),
    fic111_cv=tag('fic111_cv', 'FIC-111 flow valve output', '%', 0, 100, path=f'{A}/fic111/cv', decimals=0, history=1.0,
                  sim_spec=sine(ex('{feed} * 2.3', 57.5), 1.5, 900, noise=0.6)),
    at111_ffa=tag('at111_ffa', 'AT-111 crude FFA', '%', 0, 10, path=f'{A}/at111/ffa', decimals=2, history=0.02,
                  sim_spec=sine(rv('rcp_ffa_in', FFA_IN), 0.12, 7200, noise=0.01)),
    e111_tt=tag('e111_tt', 'E-111 crude after economiser', '°C', 0, 150, path=f'{A}/e111/outlet', history=0.2,
                sim_spec=sine(82, 0.8, 2400, noise=0.1)),
    e112_tt=tag('e112_tt', 'E-112 crude after steam heater', '°C', 0, 150, path=f'{A}/e112/outlet', history=0.2,
                sim_spec=sine(90, 0.5, 1800, noise=0.1),
                alarm={'warn': 100.0, 'low_warn': 80.0, 'deadband': 0.5,
                       'action': 'Degumming temperature off: check the E-112 steam valve and trap.'}),
)

# Area 200: degumming ----------------------------------------------------------------
A = 'degumming'
DG = dict(
    tk201_lt=tag('tk201_lt', 'TK-201 phosphoric acid tank level', '%', 0, 100, path=f'{A}/tk201/level', history=0.2,
                 sim_spec=seq([[36000, 64, 18], [1800, 18, 64]], 0),
                 alarm={'low_warn': 20.0, 'low_crit': 10.0, 'deadband': 1.0,
                        'action': 'Acid tank low: refill from the IBC before dosing stops.'}),
    p201_kgh=tag('p201_kgh', 'P-201 acid dosing', 'kg/h', 0, 60, path=f'{A}/p201/flow', history=0.1,
                 sim_spec=sine(ex('{feed} * {acid} * 10', FEED * ACID * 10), 0.2, 1200, noise=0.05),
                 alarm={'low_warn': 3.0, 'deadband': 0.3, 'on_delay_secs': 20,
                        'action': 'Acid dosing stopped: check pump P-201 and the suction line; gums will carry over to bleaching.'}),
    acid_pct=tag('dg_acid_pct', 'Acid dosage', '%', 0, 0.5, path=f'{A}/dosage', decimals=3,
                 sim_spec=sine(rv('rcp_acid_pct', ACID), 0.001, 1200)),
    m201_run=tag('m201_run', 'M-201 high-shear mixer running', '', 0, 1, path=f'{A}/m201/run', bool_=True,
                 sim_spec=const(1)),
    r201_lt=tag('r201_lt', 'R-201 retention vessel level', '%', 0, 100, path=f'{A}/r201/level', decimals=0,
                history=0.5, sim_spec=sine(62, 1.5, 600, noise=0.2)),
    r201_tt=tag('r201_tt', 'R-201 retention temperature', '°C', 0, 150, path=f'{A}/r201/temperature', history=0.2,
                sim_spec=sine(88, 0.4, 1800, noise=0.05)),
    r201_min=tag('r201_min', 'R-201 retention time', 'min', 0, 60, path=f'{A}/r201/retention', decimals=0,
                 sim_spec=sine(ex('500 / {feed}', 20), 0.4, 1800)),
)

# Area 300: bleaching ------------------------------------------------------------------
A = 'bleaching'
BL = dict(
    si301_lt=tag('si301_lt', 'SI-301 bleaching earth silo level', '%', 0, 100, path=f'{A}/si301/level', history=0.2,
                 sim_spec=seq([[9000, 86, 16], [900, 16, 86]], 0, noise=0.1),
                 alarm={'low_warn': 20.0, 'low_crit': 8.0, 'deadband': 1.0,
                        'action': 'Bleaching earth silo low: call for a big-bag refill; dosing stops below 5 %.'}),
    sc301_kgh=tag('sc301_kgh', 'SC-301 bleaching earth dosing', 'kg/h', 0, 600, path=f'{A}/sc301/flow', decimals=0,
                  history=1.0, sim_spec=sine(ex('{feed} * {be} * 10', FEED * BE * 10), 3, 1200, noise=1.0),
                  alarm={'low_warn': 40.0, 'deadband': 5.0, 'on_delay_secs': 30,
                         'action': 'Earth dosing stopped: check the screw SC-301 and the silo outlet; colour will go off spec.'}),
    be_pct=tag('bl_be_pct', 'Bleaching earth dosage', '%', 0, 3, path=f'{A}/dosage', decimals=2,
               sim_spec=sine(rv('rcp_be_pct', BE), 0.01, 1200)),
    t301_lt=tag('t301_lt', 'T-301 slurry tank level', '%', 0, 100, path=f'{A}/t301/level', decimals=0, history=0.5,
                sim_spec=sine(55, 2, 700, noise=0.3)),
    t301_tt=tag('t301_tt', 'T-301 slurry temperature', '°C', 0, 150, path=f'{A}/t301/temperature', history=0.2,
                sim_spec=sine(90, 0.5, 1500)),
    t301_agit=tag('t301_agit', 'T-301 agitator running', '', 0, 1, path=f'{A}/t301/agitator', bool_=True,
                  sim_spec=const(1)),
    b301_pt=tag('b301_pt', 'B-301 bleacher pressure', 'mbar', 0, 1100, path=f'{A}/b301/pressure', decimals=0,
                history=2.0, sim_spec=sine(62, 4, 900, noise=1.0),
                alarm={'warn': 120.0, 'crit': 250.0, 'deadband': 5.0, 'on_delay_secs': 10,
                       'action': 'Bleacher vacuum lost: hot oil meets air and oxidises. Check the bleacher ejector steam and the vacuum line.'}),
    tic301_pv=tag('tic301_pv', 'TIC-301 bleacher temperature', '°C', 0, 150, path=f'{A}/tic301/pv', history=0.2,
                  sim_spec=sine(rv('rcp_bleach_temp', BT), 0.4, 1200, noise=0.05),
                  alarm={'warn': 115.0, 'low_warn': 90.0, 'deadband': 0.5,
                         'action': 'Bleaching temperature off: check the steam valve of the bleacher heater.'}),
    tic301_sp=tag('tic301_sp', 'TIC-301 bleacher setpoint', '°C', 0, 150, path=f'{A}/tic301/sp',
                  sim_spec=const(rv('rcp_bleach_temp', BT))),
    tic301_cv=tag('tic301_cv', 'TIC-301 steam valve output', '%', 0, 100, path=f'{A}/tic301/cv', decimals=0,
                  history=1.0, sim_spec=sine(42, 3, 1200, noise=0.8)),
    b301_lt=tag('b301_lt', 'B-301 bleacher level', '%', 0, 100, path=f'{A}/b301/level', decimals=0, history=0.5,
                sim_spec=sine(68, 1.5, 800, noise=0.2)),
    b301_steam=tag('b301_steam', 'B-301 sparge steam', 'kg/h', 0, 200, path=f'{A}/b301/sparge_steam', decimals=0,
                   history=1.0, sim_spec=sine(60, 3, 1100, noise=0.5)),
    b301_min=tag('b301_min', 'B-301 contact time', 'min', 0, 90, path=f'{A}/b301/contact_time', decimals=0,
                 sim_spec=sine(ex('750 / {feed}', 30), 0.5, 1800)),
)

# Area 400: leaf filters and polishing filter ----------------------------------------
A = 'filtration'
LF_NAMES = ['Idle'] + [n for n, _ in LF_STEPS]
LF = {}
for k, x in enumerate(['a', 'b']):
    u = f'f401{x}'
    name = f'F-401{x.upper()}'
    p = f'{A}/{u}'
    ph = -k * (LF_T // 2)
    d = [s for _, s in LF_STEPS]
    LF[x] = dict(
        name=name,
        step=tag(f'{u}_step', f'{name} step', '', 0, 6, path=f'{p}/step', decimals=0,
                 sim_spec=seq(steps_of(LF_STEPS, [1, 2, 3, 4, 5, 6]), ph),
                 cfg={'batch': {
                     'unit': name, 'kind': 'leaf_filter',
                     'steps': LF_NAMES,
                     'start_step': 1,
                     'number': ref(f'{u}_cycle'),
                     'values': [
                         {'name': 'Oil filtered', 'tag': ref(f'{u}_oil_m3'), 'agg': 'max', 'unit': 'm³', 'daily': 'sum'},
                         {'name': 'Final dP', 'tag': ref(f'{u}_dp'), 'agg': 'max', 'unit': 'bar', 'daily': 'avg'},
                         {'name': 'Drying steam', 'tag': ref(f'{u}_blow_kg'), 'agg': 'max', 'unit': 'kg', 'daily': 'sum'},
                     ]}}),
        step_min=tag(f'{u}_step_min', f'{name} time in step', 'min', 0, 60, path=f'{p}/step_time',
                     sim_spec=seq([[s, 0, s / 60] for s in d], ph), history=0.5),
        cycle=tag(f'{u}_cycle', f'{name} cycle number', '', 0, 999999, path=f'{p}/cycle', decimals=0,
                  sim_spec={'wave': 'count', 'period': LF_T, 'epoch': EPOCH, 'phase': ph, 'start': 1}),
        dp=tag(f'{u}_dp', f'{name} differential pressure', 'bar', 0, 6, path=f'{p}/dp', decimals=2, history=0.03,
               sim_spec=seq([[d[0], 0.1, 0.2], [d[1], 0.25, 0.45], {'d': d[2], 'from': 0.55, 'to': 3.05},
                             [d[3], 0.1, 0.0], [d[4], 0, 0], [d[5], 0, 0]], ph, noise=0.02, min=0,
                            **({'vary': 0.6, 'seed': 41} if x == 'b' else {'vary': 0.15, 'seed': 40})),
               alarm={'warn': 3.4, 'crit': 4.0, 'deadband': 0.1, 'on_delay_secs': 10,
                      'action': 'Filter cake full: switch filtration to the other leaf filter and start the cake drying on this one.'}),
        flow=tag(f'{u}_flow', f'{name} filtrate flow', 'm³/h', 0, 50, path=f'{p}/flow', history=0.3,
                 sim_spec=seq([[d[0], 0, 0], [d[1], 18, 18], [d[2], ex('{feed} * 1.1', 27.5), ex('{feed} * 1.1', 27.5)],
                               [d[3], 0, 0], [d[4], 0, 0], [d[5], 0, 0]], ph, noise=0.2, min=0)),
        oil=tag(f'{u}_oil_m3', f'{name} oil filtered this cycle', 'm³', 0, 50, path=f'{p}/oil', history=0.1,
                sim_spec=seq([[d[0] + d[1], 0, 0], [d[2], 0, ex(f'{{feed}} * 1.1 * {d[2]} / 3600', 9.2)],
                              [d[3] + d[4] + d[5], ex(f'{{feed}} * 1.1 * {d[2]} / 3600', 9.2),
                               ex(f'{{feed}} * 1.1 * {d[2]} / 3600', 9.2)]], ph, min=0)),
        blow=tag(f'{u}_blow_kg', f'{name} drying steam this cycle', 'kg', 0, 500, path=f'{p}/drying_steam', decimals=0,
                 sim_spec=seq([[d[0] + d[1] + d[2], 0, 0], [d[3], 0, 140], [d[4] + d[5], 140, 140]], ph,
                              vary=0.08, scale=True, seed=42 + k, min=0)),
        vib=tag(f'{u}_vibrator', f'{name} cake discharge vibrator', '', 0, 1, path=f'{p}/vibrator', bool_=True,
                sim_spec=seq(steps_of(LF_STEPS, [0, 0, 0, 0, 1, 0]), ph)),
        lt=tag(f'{u}_lt', f'{name} vessel level', '%', 0, 100, path=f'{p}/level', decimals=0, history=0.5,
               sim_spec=seq([[d[0], 0, 100], [d[1], 100, 100], [d[2], 100, 100], [d[3], 100, 0], [d[4], 0, 0],
                             [d[5], 0, 0]], ph, min=0, max=100)),
        mode=internal(f'{u}_mode', f'{name} mode (0 auto, 1 manual)', '', 0, 1, path=f'{p}/mode', decimals=0),
        hold=internal(f'{u}_hold_cmd', f'{name} hold request', '', 0, 1, path=f'{p}/hold', decimals=0),
    )
FL = dict(
    f402_dp=tag('f402_dp', 'F-402 polishing filter differential pressure', 'bar', 0, 4, path=f'{A}/f402/dp', decimals=2,
                history=0.03, sim_spec=seq([[20400, 0.25, 1.35], [600, 0.2, 0.2]], 0, noise=0.01),
                alarm={'warn': 1.5, 'crit': 2.0, 'deadband': 0.05,
                       'action': 'Polishing filter blocked: change over to the clean housing and replace the bags.'}),
    tk411_lt=tag('tk411_lt', 'TK-411 bleached oil buffer level', '%', 0, 100, path=f'{A}/tk411/level', decimals=0,
                 history=0.5, sim_spec=sine(58, 6, 2400, noise=0.2),
                 alarm={'warn': 88.0, 'low_warn': 15.0, 'deadband': 1.0,
                        'action': 'Bleached oil buffer off level: match the deodoriser feed to the bleaching rate.'}),
    tk411_tt=tag('tk411_tt', 'TK-411 bleached oil temperature', '°C', 0, 150, path=f'{A}/tk411/temperature',
                 history=0.2, sim_spec=sine(98, 0.6, 1800)),
)

# Area 500: deodoriser / deacidifier ---------------------------------------------------
A = 'deodoriser'
DEO = dict(
    e501_in=tag('e501_cold_in', 'E-501 bleached oil in', '°C', 0, 300, path=f'{A}/e501/cold_in', history=0.3,
                sim_spec=sine(98, 0.6, 1800, noise=0.1)),
    e501_out=tag('e501_cold_out', 'E-501 bleached oil out (recovered heat)', '°C', 0, 300, path=f'{A}/e501/cold_out',
                 history=0.3, sim_spec=sine(ex('{dt} - 27', 235), 0.8, 3600, noise=0.2)),
    e501_hot_out=tag('e501_hot_out', 'E-501 deodorised oil out', '°C', 0, 300, path=f'{A}/e501/hot_out',
                     history=0.3, sim_spec=sine(132, 1.2, 3600, noise=0.2)),
    e501_eff=tag('e501_recovery', 'E-501 heat recovery', '%', 0, 100, path=f'{A}/e501/recovery', decimals=0,
                 sim_spec=sine(77, 1.0, 21600)),
    tic502_pv=tag('tic502_pv', 'TIC-502 deodoriser oil temperature', '°C', 0, 300, path=f'{A}/tic502/pv',
                  history=0.3,
                  sim_spec=seq([[HOT_T - 900, rv('rcp_deo_temp', DT), rv('rcp_deo_temp', DT)],
                                [240, rv('rcp_deo_temp', DT), ex('clamp({dt} + 10, 272, 290)', 272)],
                                [240, ex('clamp({dt} + 10, 272, 290)', 272), ex('clamp({dt} + 10, 272, 290)', 272)],
                                [420, ex('clamp({dt} + 10, 272, 290)', 272), rv('rcp_deo_temp', DT)]],
                               HOT_T // 2, noise=0.25),
                  alarm={'warn': 268.0, 'crit': 275.0, 'deadband': 1.0, 'on_delay_secs': 10,
                         'action': 'Deodoriser too hot: trans fats and colour fixation rise. Cut the thermal-oil valve, check TIC-502 in manual.'}),
    tic502_sp=tag('tic502_sp', 'TIC-502 setpoint', '°C', 0, 300, path=f'{A}/tic502/sp',
                  sim_spec=const(rv('rcp_deo_temp', DT))),
    tic502_cv=tag('tic502_cv', 'TIC-502 thermal-oil valve output', '%', 0, 100, path=f'{A}/tic502/cv', decimals=0,
                  history=1.0,
                  sim_spec=seq([[HOT_T - 900, 48, 48], [240, 48, 72], [240, 72, 20], [420, 20, 48]], HOT_T // 2,
                               noise=1.0, min=0, max=100)),
    c501_top=tag('c501_top_pt', 'C-501 column top pressure (vacuum)', 'mbar', 0, 20, path=f'{A}/c501/top_pressure',
                 decimals=2, history=0.05,
                 sim_spec=seq([[VAC_T - 900, 2.4, 2.4], [120, 2.4, 7.4], [240, 7.4, 7.0], [300, 7.0, 2.6],
                               [240, 2.6, 2.4]], 0, noise=0.06, min=0.5),
                 alarm={'warn': 4.0, 'crit': 6.0, 'deadband': 0.2, 'on_delay_secs': 5,
                        'action': 'Vacuum loss: FFA and odour stay in the oil. Check the motive steam of EJ-602/EJ-604, the ice condenser in service and the barometric water; divert off-spec oil to rework.'}),
    c501_dp=tag('c501_dp', 'C-501 packing differential pressure', 'mbar', 0, 10, path=f'{A}/c501/dp', decimals=2,
                history=0.05, sim_spec=sine(1.3, 0.08, 2600, noise=0.02)),
    c501_top_tt=tag('c501_top_tt', 'C-501 column top vapour temperature', '°C', 0, 300, path=f'{A}/c501/top_temperature',
                    history=0.3, sim_spec=sine(ex('{dt} - 12', 250), 0.8, 2000, noise=0.2)),
    fic503_pv=tag('fic503_pv', 'FIC-503 stripping steam', 'kg/h', 0, 800, path=f'{A}/fic503/pv', decimals=0, history=2.0,
                  sim_spec=sine(ex('{feed} * {strip} * 10', FEED * STRIP * 10), 4, 1300, noise=1.5)),
    fic503_sp=tag('fic503_sp', 'FIC-503 stripping steam setpoint', 'kg/h', 0, 800, path=f'{A}/fic503/sp', decimals=0,
                  sim_spec=const(ex('{feed} * {strip} * 10', FEED * STRIP * 10))),
    d502_tt=tag('d502_tt', 'D-502 retention trays temperature', '°C', 0, 300, path=f'{A}/d502/temperature',
                history=0.3, sim_spec=sine(ex('{dt} - 3', 259), 0.6, 2400, noise=0.15)),
    d502_lt=tag('d502_lt', 'D-502 retention trays level', '%', 0, 100, path=f'{A}/d502/level', decimals=0,
                history=0.5, sim_spec=sine(54, 2, 900, noise=0.3)),
    d502_min=tag('d502_min', 'D-502 retention time', 'min', 0, 180, path=f'{A}/d502/retention', decimals=0,
                 sim_spec=sine(ex('1500 / {feed}', 60), 1, 2400)),
    at505_ffa=tag('at505_ffa', 'AT-505 deodorised oil FFA', '%', 0, 1, path=f'{A}/at505/ffa', decimals=3,
                  history=0.003,
                  # follows the vacuum a few minutes late (analyser lag)
                  sim_spec=seq([[VAC_T - 900, 0.035, 0.035], [300, 0.035, 0.035], [300, 0.035, 0.125],
                                [300, 0.125, 0.04]], -300, noise=0.003, min=0),
                  alarm={'warn': 0.08, 'crit': 0.1, 'deadband': 0.005, 'on_delay_secs': 30,
                         'action': 'FFA out of spec: divert RBD oil to the rework tank, check the vacuum and the stripping steam, raise TIC-502 by 2 °C if both are normal.'}),
)

# Area 600: vacuum system -----------------------------------------------------------------
A = 'vacuum'
IC_NAMES = ['Standby'] + [n for n, _ in IC_STEPS]
IC = {}
for k, x in enumerate(['a', 'b']):
    u = f'ic601{x}'
    name = f'IC-601{x.upper()}'
    ph = -k * (IC_T // 2)
    d = [s for _, s in IC_STEPS]
    IC[x] = dict(
        name=name,
        step=tag(f'{u}_step', f'{name} step', '', 0, 3, path=f'{A}/{u}/step', decimals=0,
                 sim_spec=seq(steps_of(IC_STEPS, [1, 2, 3]), ph)),
        tt=tag(f'{u}_tt', f'{name} surface temperature', '°C', -40, 60, path=f'{A}/{u}/temperature', history=0.3,
               sim_spec=seq([[d[0], -29, -23], [d[1], -23, 35], [d[2], 30, -29, 'exp']], ph, noise=0.15)),
        ice=tag(f'{u}_ice', f'{name} ice load', '%', 0, 100, path=f'{A}/{u}/ice', decimals=0,
                sim_spec=seq([[d[0], 5, 92], [d[1], 92, 0], [d[2], 0, 5]], ph, min=0)),
    )
VAC = dict(
    ej602_pt=tag('ej602_pt', 'EJ-602 booster motive steam pressure', 'bar', 0, 16, path=f'{A}/ej602/motive_pressure',
                 history=0.05,
                 sim_spec=seq([[VAC_T - 900, 10.2, 10.2], [120, 10.2, 6.1], [240, 6.1, 6.3], [300, 6.3, 10.0],
                               [240, 10.0, 10.2]], 0, noise=0.05),
                 alarm={'low_warn': 8.5, 'low_crit': 7.0, 'deadband': 0.2,
                        'action': 'Motive steam low: the booster cannot hold the vacuum. Check the steam header and the reducing valve.'}),
    ej602_kgh=tag('ej602_kgh', 'EJ-602 booster steam', 'kg/h', 0, 2000, path=f'{A}/ej602/steam', decimals=0,
                  history=3.0, sim_spec=sine(680, 10, 1500, noise=3)),
    bc603_in=tag('bc603_cw_in', 'BC-603 condenser water in', '°C', 0, 60, path=f'{A}/bc603/water_in', history=0.2,
                 sim_spec=sine(30.5, 1.0, 3600)),
    bc603_out=tag('bc603_cw_out', 'BC-603 condenser water out', '°C', 0, 60, path=f'{A}/bc603/water_out', history=0.2,
                  sim_spec=sine(37.5, 1.2, 3600),
                  alarm={'warn': 42.0, 'deadband': 0.5,
                         'action': 'Condenser water too warm: the second stage loses capacity. Check the cooling tower.'}),
    ej604_kgh=tag('ej604_kgh', 'EJ-604 second-stage steam', 'kg/h', 0, 2000, path=f'{A}/ej604/steam', decimals=0,
                  history=3.0, sim_spec=sine(420, 8, 1700, noise=2)),
    vp605_run=tag('vp605_run', 'VP-605 liquid-ring vacuum pump running', '', 0, 1, path=f'{A}/vp605/run', bool_=True,
                  sim_spec=const(1)),
    vp605_trip=tag('vp605_trip', 'VP-605 vacuum pump trip', '', 0, 1, path=f'{A}/vp605/trip', bool_=True,
                   sim_spec=const(0),
                   alarm={'crit': 1.0, 'action': 'Last vacuum stage lost: start the standby pump; the deodoriser vacuum will collapse within minutes.'}),
    ch606_tt=tag('ch606_supply_tt', 'CH-606 brine supply to ice condensers', '°C', -45, 20, path=f'{A}/ch606/supply',
                 history=0.2, sim_spec=sine(-33, 0.8, 1800, noise=0.1),
                 alarm={'warn': -26.0, 'crit': -20.0, 'deadband': 0.5,
                        'action': 'Brine too warm: the ice condenser in service cannot freeze out the vapour. Check the brine chiller.'}),
    ch606_kw=tag('ch606_kw', 'CH-606 brine chiller power', 'kW', 0, 400, path=f'{A}/ch606/power', decimals=0,
                 history=2.0, sim_spec=sine(145, 18, 3600, noise=2)),
)

# Area 700: fatty-acid distillate scrubber --------------------------------------------------
A = 'fad'
FADS = dict(
    sc701_tt=tag('sc701_tt', 'SC-701 scrubber vapour out temperature', '°C', 0, 200, path=f'{A}/sc701/temperature',
                 history=0.2, sim_spec=sine(62, 1.0, 1800, noise=0.1),
                 alarm={'warn': 75.0, 'deadband': 0.5,
                        'action': 'Scrubber too warm: fatty acids carry over to the vacuum system. Check the FAD cooler E-701 water.'}),
    sc701_dp=tag('sc701_dp', 'SC-701 scrubber differential pressure', 'mbar', 0, 5, path=f'{A}/sc701/dp', decimals=2,
                 history=0.03, sim_spec=sine(0.6, 0.05, 2000, noise=0.01)),
    p701_flow=tag('p701_flow', 'P-701 FAD circulation', 'm³/h', 0, 40, path=f'{A}/p701/flow', history=0.3,
                  sim_spec=sine(14, 0.4, 1500, noise=0.1)),
    e701_tt=tag('e701_tt', 'E-701 FAD cooler outlet', '°C', 0, 150, path=f'{A}/e701/outlet', history=0.2,
                sim_spec=sine(55, 0.8, 2400)),
    fad_kgh=tag('fad_kgh', 'FAD production', 'kg/h', 0, 3000, path=f'{A}/production', decimals=0, history=3.0,
                sim_spec=sine(ex(FAD_KGH, FEED * FFA_IN * 10.8), 12, 1800, noise=4)),
    tk711_lt=tag('tk711_lt', 'TK-711 FAD tank level', '%', 0, 100, path=f'{A}/tk711/level', history=0.2,
                 sim_spec=seq([[16200, 22, 81], [1800, 81, 22]], 0, noise=0.1),
                 alarm={'warn': 88.0, 'crit': 94.0, 'deadband': 1.0,
                        'action': 'FAD tank nearly full: start the FAD dispatch pump.'}),
    fad_ffa=tag('fad_ffa', 'FAD fatty acid content', '%', 0, 100, path=f'{A}/ffa_content', decimals=1,
                sim_spec=sine(86, 1.2, 7200)),
)

# Area 800: RBD oil cooling and storage --------------------------------------------------
A = 'rbd'
RB = dict(
    e801_tt=tag('e801_tt', 'E-801 RBD oil after cooler', '°C', 0, 150, path=f'{A}/e801/outlet', history=0.2,
                sim_spec=sine(48, 1.2, 3600, noise=0.1),
                alarm={'warn': 60.0, 'crit': 70.0, 'deadband': 0.5,
                       'action': 'RBD oil to storage too hot: it oxidises in the tank. Check the cooling water to E-801.'}),
    citric=tag('p802_kgh', 'P-802 citric acid dosing', 'kg/h', 0, 10, path=f'{A}/p802/flow', decimals=2, history=0.02,
               sim_spec=sine(ex('{feed} * {citric} / 1000', FEED * CITRIC / 1000), 0.02, 1500, noise=0.005)),
    f802_dp=tag('f802_dp', 'F-802 RBD polishing filter differential pressure', 'bar', 0, 4, path=f'{A}/f802/dp',
                decimals=2, history=0.03, sim_spec=seq([[27000, 0.2, 0.9], [600, 0.15, 0.15]], -9000, noise=0.01),
                alarm={'warn': 1.5, 'deadband': 0.05, 'action': 'RBD polishing filter blocked: change over and replace the cartridges.'}),
    ft801=tag('ft801_tph', 'FT-801 RBD oil to storage', 't/h', 0, 40, path=f'{A}/ft801/flow', history=0.1,
              sim_spec=sine(ex(RBD_TPH, FEED * (1 - (FFA_IN * 1.1 + 0.55) / 100)), 0.25, 900, noise=0.08)),
    tk811_lt=tag('tk811_lt', 'TK-811 RBD oil tank level', '%', 0, 100, path=f'{A}/tk811/level', history=0.2,
                 sim_spec=seq([[21600, 12, 86], [21600, 86, 12]], 0, noise=0.05),
                 alarm={'warn': 90.0, 'crit': 95.0, 'deadband': 1.0,
                        'action': 'RBD tank nearly full: switch the run-down to the other tank.'}),
    tk811_tt=tag('tk811_tt', 'TK-811 RBD oil temperature', '°C', 0, 100, path=f'{A}/tk811/temperature', history=0.2,
                 sim_spec=sine(45, 0.6, 5400)),
    tk812_lt=tag('tk812_lt', 'TK-812 RBD oil tank level', '%', 0, 100, path=f'{A}/tk812/level', history=0.2,
                 sim_spec=seq([[21600, 80, 20], [21600, 20, 80]], 0, noise=0.05),
                 alarm={'warn': 90.0, 'crit': 95.0, 'deadband': 1.0,
                        'action': 'RBD tank nearly full: switch the run-down to the other tank.'}),
    tk812_tt=tag('tk812_tt', 'TK-812 RBD oil temperature', '°C', 0, 100, path=f'{A}/tk812/temperature', history=0.2,
                 sim_spec=sine(43, 0.5, 6000)),
    run_tk811=tag('rbd_to_tk811', 'RBD run-down to TK-811', '', 0, 1, path=f'{A}/rundown_tk811', bool_=True,
                  sim_spec=seq([[21600, 1, 1], [21600, 0, 0]], 0)),
    n2_mbar=tag('rbd_n2_mbar', 'RBD tanks nitrogen blanket', 'mbar g', 0, 50, path=f'{A}/n2_blanket', history=0.3,
                sim_spec=sine(8, 0.8, 1200, noise=0.1),
                alarm={'low_warn': 3.0, 'deadband': 0.3,
                       'action': 'Nitrogen blanket low: air reaches the oil. Check the nitrogen header and the tank breather valves.'}),
)

# Area 900: utilities ------------------------------------------------------------------------
A = 'utilities'
UT = dict(
    steam_pt=tag('b901_pt', 'B-901 steam header pressure', 'bar', 0, 20, path=f'{A}/b901/pressure', history=0.05,
                 sim_spec=sine(11.2, 0.2, 900, noise=0.04),
                 alarm={'low_warn': 9.5, 'low_crit': 8.0, 'deadband': 0.2,
                        'action': 'Steam header low: the ejectors lose vacuum first. Check the boiler firing and the steam users.'}),
    steam_tph=tag('b901_tph', 'B-901 steam flow', 't/h', 0, 10, path=f'{A}/b901/flow', decimals=2, history=0.02,
                  sim_spec=sine(ex(STEAM_TPH, FEED * STRIP / 100 + 2.35), 0.05, 1100, noise=0.01)),
    steam_t=tag('b901_t', 'B-901 steam meter', 't', 0, 1e9, path=f'{A}/b901/meter', history=0.1,
                sim_spec={'wave': 'counter', 'rate_per_hour': FEED * STRIP / 100 + 2.35, 'epoch': EPOCH, 'start': 8000},
                cfg={'report': {'daily': 'delta', 'label': 'Steam'}}),
    boiler_trip=tag('b901_trip', 'B-901 boiler trip', '', 0, 1, path=f'{A}/b901/trip', bool_=True, sim_spec=const(0),
                    alarm={'crit': 1.0, 'action': 'Boiler tripped: stripping and motive steam will fail. Reset the burner and reduce the feed.'}),
    to_sup=tag('th902_supply_tt', 'TH-902 thermal oil supply', '°C', 0, 350, path=f'{A}/th902/supply', history=0.3,
               sim_spec=sine(ex('{dt} + 28', 290), 1.0, 1500, noise=0.2),
               alarm={'warn': 305.0, 'crit': 315.0, 'deadband': 1.0,
                      'action': 'Thermal oil too hot: the oil cracks. Reduce the burner firing and check the circulation flow.'}),
    to_ret=tag('th902_return_tt', 'TH-902 thermal oil return', '°C', 0, 350, path=f'{A}/th902/return', history=0.3,
               sim_spec=sine(ex('{dt} + 6', 268), 1.0, 1500, noise=0.2)),
    to_kw=tag('th902_kw', 'TH-902 heat to the deodoriser', 'kW', 0, 2000, path=f'{A}/th902/duty', decimals=0, history=3.0,
              sim_spec=sine(ex(HEAT_KW, FEED * (DT - 236) * 0.75), 10, 1500, noise=3)),
    to_fire=tag('th902_firing', 'TH-902 burner firing', '%', 0, 100, path=f'{A}/th902/firing', decimals=0, history=1.0,
                sim_spec=sine(ex(f'{HEAT_KW} / 12', 40), 2, 1500, noise=0.5)),
    to_kwh=tag('th902_kwh', 'TH-902 heat meter', 'kWh', 0, 1e9, path=f'{A}/th902/meter', decimals=0, history=1.0,
               sim_spec={'wave': 'counter', 'rate_per_hour': FEED * (DT - 236) * 0.75, 'epoch': EPOCH, 'start': 410000},
               cfg={'report': {'daily': 'delta', 'label': 'Thermal oil heat'}}),
    cws=tag('ct903_supply_tt', 'CT-903 cooling water supply', '°C', 0, 50, path=f'{A}/ct903/supply', history=0.2,
            sim_spec=sine(30.5, 1.0, 3600),
            alarm={'warn': 33.0, 'crit': 35.0, 'deadband': 0.3,
                   'action': 'Cooling water too warm: RBD cooling and the barometric condenser suffer. Check the cooling tower fans.'}),
    cwr=tag('ct903_return_tt', 'CT-903 cooling water return', '°C', 0, 60, path=f'{A}/ct903/return', history=0.2,
            sim_spec=sine(37, 1.2, 3600)),
    cw_run=tag('p903_run', 'P-903 cooling water pump running', '', 0, 1, path=f'{A}/p903/run', bool_=True,
               sim_spec=const(1)),
    cw_trip=tag('p903_trip', 'P-903 cooling water pump trip', '', 0, 1, path=f'{A}/p903/trip', bool_=True,
                sim_spec=const(0),
                alarm={'crit': 1.0, 'action': 'Cooling water lost: start the standby pump; vacuum and RBD cooling fail next.'}),
    n2_pt=tag('n2905_pt', 'N2-905 nitrogen header pressure', 'bar', 0, 10, path=f'{A}/n2905/pressure', history=0.05,
              sim_spec=sine(6.2, 0.15, 1200, noise=0.02)),
    n2_pur=tag('n2905_purity', 'N2-905 nitrogen purity', '%', 90, 100, path=f'{A}/n2905/purity', decimals=2, history=0.02,
               sim_spec=sine(99.6, 0.08, 4000, noise=0.01),
               alarm={'low_warn': 99.0, 'low_crit': 98.0, 'deadband': 0.05,
                      'action': 'Nitrogen purity low: oxygen reaches the oil. Check the generator membranes or switch to bottled nitrogen.'}),
    air=tag('ac906_pt', 'AC-906 compressed air header', 'bar', 0, 10, path=f'{A}/ac906/pressure', decimals=2,
            history=0.05, sim_spec=sine(6.8, 0.2, 600, noise=0.02),
            alarm={'low_warn': 5.8, 'low_crit': 5.0, 'deadband': 0.1,
                   'action': 'Instrument air low: control valves will fail to their safe position. Check the compressor.'}),
    kw=tag('em907_kw', 'EM-907 refinery power', 'kW', 0, 2000, path=f'{A}/em907/power', decimals=0, history=3.0,
           sim_spec=sine(ex('{feed} * 13.5 + 95', 432.5), 18, 2400, noise=3)),
    kwh=tag('em907_kwh', 'EM-907 refinery energy meter', 'kWh', 0, 1e9, path=f'{A}/em907/meter', decimals=0, history=1.0,
            sim_spec={'wave': 'counter', 'rate_per_hour': FEED * 13.5 + 95, 'epoch': EPOCH, 'start': 920000},
            cfg={'report': {'daily': 'delta', 'label': 'Refinery electricity'}}),
)

# Line state and key figures (what a PLC or a script would compute; simulated) -----
PRODUCTION = {
    'line': 'Refinery line 1',
    'kind': 'physical_refinery',
    'shifts': [{'name': 'Shift 1', 'start': '06:00'}, {'name': 'Shift 2', 'start': '14:00'},
               {'name': 'Shift 3', 'start': '22:00'}],
    'running': ref('ln_on_line'),
    'values': [
        {'id': 'feed', 'name': 'Crude oil fed', 'tag': ref('fic111_pv'), 'agg': 'integral', 'unit': 't', 'decimals': 1},
        {'id': 'rbd', 'name': 'RBD oil produced', 'tag': ref('ft801_tph'), 'agg': 'integral', 'unit': 't', 'decimals': 1},
        {'id': 'fad', 'name': 'Fatty acid distillate', 'tag': ref('fad_kgh'), 'agg': 'integral', 'unit': 't',
         'scale': 0.001, 'decimals': 2},
        {'id': 'ffa_in', 'name': 'FFA in (crude)', 'tag': ref('at111_ffa'), 'agg': 'avg', 'unit': '%', 'decimals': 2},
        {'id': 'ffa_out', 'name': 'FFA out (RBD)', 'tag': ref('at505_ffa'), 'agg': 'avg', 'unit': '%', 'decimals': 3},
        {'id': 'ffa_out_max', 'name': 'FFA out, highest', 'tag': ref('at505_ffa'), 'agg': 'max', 'unit': '%',
         'decimals': 3},
        {'id': 'ffa_off', 'name': 'FFA above 0.08 %', 'tag': ref('at505_ffa'), 'agg': 'time_above', 'limit': 0.08,
         'unit': 'min', 'decimals': 0},
        {'id': 'acid', 'name': 'Phosphoric acid', 'tag': ref('p201_kgh'), 'agg': 'integral', 'unit': 'kg', 'decimals': 0},
        {'id': 'be', 'name': 'Bleaching earth', 'tag': ref('sc301_kgh'), 'agg': 'integral', 'unit': 'kg', 'decimals': 0},
        {'id': 'citric', 'name': 'Citric acid', 'tag': ref('p802_kgh'), 'agg': 'integral', 'unit': 'kg', 'decimals': 1},
        {'id': 'steam', 'name': 'Steam', 'tag': ref('b901_tph'), 'agg': 'integral', 'unit': 't', 'decimals': 1},
        {'id': 'heat', 'name': 'Thermal oil heat', 'tag': ref('th902_kw'), 'agg': 'integral', 'unit': 'kWh',
         'decimals': 0},
        {'id': 'power', 'name': 'Electricity', 'tag': ref('em907_kw'), 'agg': 'integral', 'unit': 'kWh', 'decimals': 0},
        {'id': 'vac', 'name': 'Deodoriser vacuum, average', 'tag': ref('c501_top_pt'), 'agg': 'avg', 'unit': 'mbar',
         'decimals': 2},
        {'id': 'vac_max', 'name': 'Deodoriser vacuum, worst', 'tag': ref('c501_top_pt'), 'agg': 'max', 'unit': 'mbar',
         'decimals': 2},
        {'id': 'vac_off', 'name': 'Vacuum above 4 mbar', 'tag': ref('c501_top_pt'), 'agg': 'time_above', 'limit': 4.0,
         'unit': 'min', 'decimals': 0},
        {'id': 'deo_t', 'name': 'Deodoriser temperature, average', 'tag': ref('tic502_pv'), 'agg': 'avg', 'unit': '°C',
         'decimals': 1},
    ],
    'derived': [
        {'name': 'Refining loss', 'op': 'pct_drop', 'of': ['feed', 'rbd'], 'unit': '%', 'decimals': 2},
        {'name': 'RBD yield', 'op': 'ratio', 'of': ['rbd', 'feed'], 'scale': 100, 'unit': '%', 'decimals': 2},
        {'name': 'FFA reduction', 'op': 'pct_drop', 'of': ['ffa_in', 'ffa_out'], 'unit': '%', 'decimals': 1},
        {'name': 'Phosphoric acid per tonne', 'op': 'ratio', 'of': ['acid', 'feed'], 'unit': 'kg/t', 'decimals': 2},
        {'name': 'Bleaching earth per tonne', 'op': 'ratio', 'of': ['be', 'feed'], 'unit': 'kg/t', 'decimals': 1},
        {'name': 'Citric acid per tonne', 'op': 'ratio', 'of': ['citric', 'feed'], 'scale': 1000, 'unit': 'g/t',
         'decimals': 0},
        {'name': 'Steam per tonne', 'op': 'ratio', 'of': ['steam', 'feed'], 'scale': 1000, 'unit': 'kg/t',
         'decimals': 0},
        {'name': 'Thermal oil heat per tonne', 'op': 'ratio', 'of': ['heat', 'feed'], 'unit': 'kWh/t', 'decimals': 1},
        {'name': 'Electricity per tonne', 'op': 'ratio', 'of': ['power', 'feed'], 'unit': 'kWh/t', 'decimals': 1},
    ],
}
A = 'kpi'
KPI = dict(
    on_line=tag('ln_on_line', 'Refinery line on line', '', 0, 1, path='line/on_line', bool_=True, sim_spec=const(1),
                cfg={'production': PRODUCTION}),
    loss=tag('kpi_loss_pct', 'Refining loss', '%', 0, 15, path=f'{A}/refining_loss', decimals=2,
             sim_spec=sine(ex(LOSS, FFA_IN * 1.1 + 0.55), 0.05, 3600)),
    ffa_red=tag('kpi_ffa_reduction', 'FFA reduction', '%', 0, 100, path=f'{A}/ffa_reduction', decimals=1,
                sim_spec=sine(99.1, 0.1, 3600)),
    be_t=tag('kpi_be_kg_t', 'Bleaching earth per tonne', 'kg/t', 0, 30, path=f'{A}/bleaching_earth', decimals=1,
             sim_spec=sine(ex('{be} * 10', BE * 10), 0.1, 2400)),
    steam_t=tag('kpi_steam_kg_t', 'Steam per tonne', 'kg/t', 0, 300, path=f'{A}/steam', decimals=0,
                sim_spec=sine(ex(f'({STEAM_TPH}) * 1000 / {{feed}}', 106), 1.5, 2400)),
    kwh_t=tag('kpi_kwh_t', 'Electricity per tonne', 'kWh/t', 0, 60, path=f'{A}/electricity', decimals=1,
              sim_spec=sine(ex('13.5 + 95 / {feed}', 17.3), 0.4, 2400)),
)

# Recipes: feedstocks / product grades (internal tags) ------------------------------------
A = 'recipe'
RCP = dict(
    feed=internal('rcp_feed_tph', 'Recipe: crude feed rate', 't/h', 5, 40, path=f'{A}/feed_rate'),
    ffa=internal('rcp_ffa_in', 'Recipe: crude FFA (feedstock nominal)', '%', 0, 10, path=f'{A}/ffa_in', decimals=2),
    acid=internal('rcp_acid_pct', 'Recipe: phosphoric acid dosage', '%', 0, 0.3, path=f'{A}/acid', decimals=3),
    be=internal('rcp_be_pct', 'Recipe: bleaching earth dosage', '%', 0, 3, path=f'{A}/bleaching_earth', decimals=2),
    bt=internal('rcp_bleach_temp', 'Recipe: bleaching temperature', '°C', 80, 120, path=f'{A}/bleach_temp'),
    dt=internal('rcp_deo_temp', 'Recipe: deodoriser temperature', '°C', 220, 270, path=f'{A}/deo_temp'),
    strip=internal('rcp_strip_pct', 'Recipe: stripping steam', '% of feed', 0.3, 3, path=f'{A}/stripping_steam',
                   decimals=2),
    citric=internal('rcp_citric_ppm', 'Recipe: citric acid', 'ppm', 0, 200, path=f'{A}/citric', decimals=0),
    ffa_max=internal('rcp_ffa_out_max', 'Recipe: RBD FFA specification', '%', 0, 0.3, path=f'{A}/ffa_spec', decimals=3),
    number=internal('rcp_number', 'Recipe in use', '', 0, 99, path=f'{A}/number', decimals=0),
)

RECIPES = [
    ('Crude palm oil (CPO), standard', 1, 'CPO at about 4 % FFA to RBD palm oil.',
     dict(rcp_feed_tph=FEED, rcp_ffa_in=FFA_IN, rcp_acid_pct=ACID, rcp_be_pct=BE, rcp_bleach_temp=BT, rcp_deo_temp=DT,
          rcp_strip_pct=STRIP, rcp_citric_ppm=CITRIC, rcp_ffa_out_max=0.1)),
    ('Crude palm oil, high FFA', 2, 'CPO above 5 % FFA: lower rate, more earth, hotter and more steam.',
     dict(rcp_feed_tph=22, rcp_ffa_in=5.5, rcp_acid_pct=0.08, rcp_be_pct=1.5, rcp_bleach_temp=108, rcp_deo_temp=265,
          rcp_strip_pct=1.5, rcp_citric_ppm=60, rcp_ffa_out_max=0.1)),
    ('Crude palm kernel oil (CPKO)', 3, 'Lauric oil: less earth, lower deodoriser temperature.',
     dict(rcp_feed_tph=20, rcp_ffa_in=3.0, rcp_acid_pct=0.05, rcp_be_pct=0.8, rcp_bleach_temp=100, rcp_deo_temp=245,
          rcp_strip_pct=1.0, rcp_citric_ppm=40, rcp_ffa_out_max=0.1)),
    ('Crude coconut oil (CNO)', 4, 'Lauric oil with low FFA: gentle conditions.',
     dict(rcp_feed_tph=18, rcp_ffa_in=2.0, rcp_acid_pct=0.04, rcp_be_pct=0.6, rcp_bleach_temp=100, rcp_deo_temp=235,
          rcp_strip_pct=0.9, rcp_citric_ppm=40, rcp_ffa_out_max=0.1)),
]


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

    def flow(self, pid, pts, run_expr, color=OIL, sw=6):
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


SCENE = 'refinery_3d'
# Where each 2D screen sits in the 3D screen ('' = the whole plant).
AREA_3D = {DEV: '', 'pretreatment': 'bleaching', 'filtration': 'filtration', 'deodoriser': 'deodoriser',
           'vacuum': 'vacuum', 'rbd_storage': 'rbd', 'utilities': 'utilities', 'alarms_trends': ''}

NAV = [(DEV, 'Overview'), ('pretreatment', 'Pretreatment'), ('filtration', 'Filtration'),
       ('deodoriser', 'Deodoriser'), ('vacuum', 'Vacuum'), ('rbd_storage', 'RBD & storage'),
       ('utilities', 'Utilities'), ('alarms_trends', 'Alarms & trends')]


def header(s, title):
    s.rect('hdr', 0, 0, 1920, 64, fill='#cfd3d8', stroke='none', sw=0, radius=0)
    s.text('hdr_plant', 24, 6, 420, 30, 'Physical refinery · Line 1', 20, fontWeight='bold')
    s.text('hdr_title', 24, 34, 420, 24, title, 14, color=MUTED)
    if s.id in AREA_3D:
        s.button('nav_3d', 304, 9, 92, 24, '3D view ›', s3.button_3d(SCENE, AREA_3D[s.id]), size=12)
    x = 440
    for sid, label in NAV:
        w = 150 if sid in ('alarms_trends', 'pretreatment', 'rbd_storage') else 126
        s.button(f'nav_{sid}', x, 12, w, 40, label, [{'do': 'open', 'screen': sid, 'as': 'replace'}],
                 active=(sid == s.id), size=14)
        x += w + 6
    s.button('nav_recipe', x + 6, 12, 110, 40, 'Recipe', [{'do': 'open', 'screen': 'recipe', 'as': 'popup'}])
    s.value('hdr_grade', 1640, 8, 140, 20, RCP['number'], 'grade %.0f', 12, align='right', color=MUTED,
            fontFamily=None)
    s.text('hdr_sim', 1790, 16, 110, 32, 'SIMULATION', 12, align='center', fontWeight='bold', color='#ffffff',
           background=MUTED)


def banner_expr(step_ref, names, idle='IDLE'):
    cases = [{'op': '==', 'v': i, 'out': n.split(' (')[0].upper()} for i, n in enumerate(names) if i > 0]
    return mp(v(step_ref), cases, idle)


def vessel(s, pid, x, y, w, h, level_ref=None, fill=OIL, label=None, actions=None, cone=True, dish=False):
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


def leaf_filter(s, pid, x, y, w, h, f, actions=None):
    """A horizontal-tank leaf filter: shell, leaves, a level fill."""
    s.add(f'{pid}_shell', 'shape', x, y, w, h, shape='round_rect', radius=h / 2, fill=OIL, fillBackground=BODY,
          fillPercent=0, stroke=STROKE, strokeWidth=2, bindings={'fillPercent': expr(f'clamp({v(f["lt"])}, 0, 100)')},
          label=f['name'], actions=actions)
    for i in range(9):
        lx = x + h / 2 + i * (w - h) / 8
        s.line(f'{pid}_leaf{i}', [[lx, y + 10], [lx, y + h - 10]], color=STROKE, sw=3,
               bindings={'stroke': mp(v(f['step']), [{'op': '==', 'v': 3, 'out': '#6b5a2e'}], STROKE)})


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
FIC111 = [{'do': 'open', 'screen': 'fic111_faceplate', 'as': 'popup'}]
TIC502 = [{'do': 'open', 'screen': 'tic502_faceplate', 'as': 'popup'}]
B301 = [{'do': 'open', 'screen': 'b301_faceplate', 'as': 'popup'}]
VACFP = [{'do': 'open', 'screen': 'vacuum_faceplate', 'as': 'popup'}]


def lf_pop(x):
    return [{'do': 'open', 'screen': f'f401{x}_faceplate', 'as': 'popup'}]


def go(sid):
    return [{'do': 'open', 'screen': sid, 'as': 'replace'}]


RUN = f'{v(CR["p111_run"])} >= 1'

# Overview -------------------------------------------------------------------------
ov = Screen(DEV, 'Refinery overview', sim=True)
header(ov, 'Overview: crude to RBD oil')
ov.text('ov_flow', 40, 78, 1400, 24,
        'Crude  ›  degumming  ›  bleaching  ›  leaf filters  ›  deodoriser / deacidifier  ›  RBD oil      '
        'vapours  ›  FAD scrubber  ›  vacuum system', 14, color=MUTED)
# section frames
for i, (pid, x, w, title, target) in enumerate([
        ('s_crude', 30, 250, 'Crude', 'pretreatment'), ('s_degum', 290, 230, 'Degumming', 'pretreatment'),
        ('s_bleach', 530, 270, 'Bleaching', 'pretreatment'), ('s_filt', 810, 290, 'Filtration', 'filtration'),
        ('s_deo', 1110, 420, 'Deodoriser / deacidifier', 'deodoriser'), ('s_rbd', 1540, 350, 'RBD oil', 'rbd_storage')]):
    ov.rect(f'{pid}_fr', x, 110, w, 520, fill=PANEL, stroke=PANEL_LINE)
    ov.text(f'{pid}_h', x + 12, 116, w - 24, 24, title, 15, fontWeight='bold')
    ov.add(f'{pid}_go', 'shape', x, 110, w, 30, shape='rect', fill='none', stroke='none', strokeWidth=0,
           label=f'Open {title}', actions=go(target))
# Crude day tank and feed
vessel(ov, 'tk111', 60, 160, 120, 260, CR['tk111_lt'], fill=CRUDE, label='TK-111', actions=go('pretreatment'))
ov.text('tk111_n', 40, 430, 160, 22, 'TK-111 day tank', 14, align='center', fontWeight='bold')
ov.value('tk111_l', 40, 452, 160, 20, CR['tk111_lt'], '%.0f %%', 14, align='center')
pump(ov, 'p111', 200, 380, CR['p111_run'], 'P-111', CR['p111_trip'])
ov.flow('feed1', [[180, 402], [200, 402]], RUN, CRUDE)
ov.flow('feed2', [[244, 402], [305, 402], [305, 330], [330, 330]], RUN, CRUDE)
ov.rect('fic111_box', 44, 500, 220, 110, fill='#ffffff', stroke=STROKE, sw=1, radius=3, label='FIC-111', actions=FIC111)
ov.text('fic111_n', 54, 504, 200, 20, 'FIC-111 crude feed', 13, fontWeight='bold')
ov.value('fic111_v', 54, 528, 200, 32, CR['fic111_pv'], '%.1f t/h', 24, align='right', fontWeight='bold')
ov.value('ffa_in_v', 54, 566, 200, 22, CR['at111_ffa'], 'FFA in %.2f %%', 14, align='right', color=MUTED)
ov.value('sp_v', 54, 586, 200, 20, CR['fic111_sp'], 'SP %.1f t/h', 12, align='right', color=MUTED)
# Degumming
ov.rect('m201', 330, 300, 60, 60, fill=BODY, stroke=STROKE, sw=2, radius=30, label='M-201', actions=go('pretreatment'))
ov.text('m201_n', 310, 362, 100, 18, 'M-201', 12, align='center', fontWeight='bold')
vessel(ov, 'r201', 410, 200, 90, 230, DG['r201_lt'], fill=CRUDE, label='R-201', actions=go('pretreatment'))
ov.flow('dg1', [[390, 330], [410, 330]], RUN, CRUDE)
ov.text('r201_n', 390, 440, 130, 22, 'R-201', 14, align='center', fontWeight='bold')
ov.value('acid_v', 300, 470, 210, 22, DG['p201_kgh'], 'acid %.1f kg/h', 14, align='center')
ov.value('acid_p', 300, 494, 210, 20, DG['acid_pct'], '%.3f %% dosage', 12, align='center', color=MUTED)
ov.value('r201_t', 300, 516, 210, 20, DG['r201_tt'], '%.1f °C', 14, align='center')
ov.flow('dg2', [[500, 380], [520, 380], [520, 250], [600, 250]], RUN, CRUDE)
# Bleaching
vessel(ov, 'b301', 600, 190, 120, 260, BL['b301_lt'], fill=OIL, label='B-301', actions=B301)
ov.text('b301_n', 580, 456, 160, 22, 'B-301 bleacher', 14, align='center', fontWeight='bold')
ov.value('b301_p', 560, 480, 240, 22, BL['b301_pt'], '%.0f mbar', 15, align='center',
         bindings={'color': mp(v(BL['b301_pt']), [{'op': '>=', 'v': 120, 'out': ALARM}], INK)})
ov.value('b301_t', 560, 502, 240, 22, BL['tic301_pv'], '%.1f °C', 15, align='center')
ov.value('be_v', 560, 526, 240, 20, BL['sc301_kgh'], 'earth %.0f kg/h', 13, align='center', color=MUTED)
ov.value('be_si', 560, 548, 240, 20, BL['si301_lt'], 'silo %.0f %%', 13, align='center', color=MUTED,
         bindings={'color': mp(v(BL['si301_lt']), [{'op': '<=', 'v': 20, 'out': WARN}], MUTED)})
ov.flow('bl1', [[720, 400], [790, 400], [790, 210], [830, 210]], RUN, OIL)
# Leaf filters
for k, x in enumerate(['a', 'b']):
    f = LF[x]
    yy = 170 + k * 200
    leaf_filter(ov, f'lf{x}', 830, yy, 170, 80, f, actions=lf_pop(x))
    ov.text(f'lf{x}_n', 1006, yy, 90, 22, f['name'], 14, fontWeight='bold')
    ov.text(f'lf{x}_st', 830, yy + 88, 260, 22, 'IDLE', 12, align='center', fontWeight='bold', color='#ffffff',
            background=MUTED, bindings={'text': banner_expr(f['step'], LF_NAMES)})
    ov.value(f'lf{x}_dp', 830, yy + 114, 260, 20, f['dp'], 'dP %.2f bar', 13, align='center',
             bindings={'color': mp(v(f['dp']), [{'op': '>=', 'v': 3.4, 'out': ALARM}], INK)})
    ov.value(f'lf{x}_c', 830, yy + 134, 260, 20, f['cycle'], 'cycle %05.0f', 12, align='center', color=MUTED)
ov.value('f402_v', 830, 580, 260, 20, FL['f402_dp'], 'F-402 polishing dP %.2f bar', 12, align='center', color=MUTED)
ov.flow('fl1', [[1000, 250], [1080, 250], [1080, 560], [1140, 560]], RUN, OIL)
# Deodoriser: heat recovery, heater, column
exchanger(ov, 'e501', 1140, 520, 80, 60, 'E-501', actions=go('deodoriser'), above=True)
exchanger(ov, 'e502', 1250, 520, 80, 60, 'E-502', actions=TIC502, above=True)
ov.flow('dd1', [[1220, 550], [1250, 550]], RUN, OIL)
ov.flow('dd2', [[1330, 550], [1360, 550], [1360, 160], [1400, 160]], RUN, OIL)
ov.add('c501', 'shape', 1400, 150, 90, 370, shape='round_rect', radius=30, fill=BODY, stroke=STROKE, strokeWidth=2,
       label='C-501', actions=go('deodoriser'))
for i in range(4):
    ov.line(f'c501_pk{i}', [[1404, 200 + i * 60], [1486, 240 + i * 60]], color=PIPE, sw=2)
ov.text('c501_n', 1496, 480, 60, 22, 'C-501', 14, fontWeight='bold')
ov.value('tic502_v', 1140, 156, 210, 30, DEO['tic502_pv'], '%.1f °C', 22, align='right', fontWeight='bold',
         bindings={'color': mp(v(DEO['tic502_pv']), [{'op': '>=', 'v': 268, 'out': ALARM}], INK)})
ov.text('tic502_l', 1140, 186, 210, 18, 'TIC-502 oil temperature', 12, align='right', color=MUTED)
ov.value('vac_v', 1140, 214, 210, 30, DEO['c501_top'], '%.2f mbar', 22, align='right', fontWeight='bold',
         bindings={'color': mp(v(DEO['c501_top']), [{'op': '>=', 'v': 4, 'out': ALARM}], INK)})
ov.text('vac_l', 1140, 244, 210, 18, 'column top vacuum', 12, align='right', color=MUTED)
ov.value('strip_v', 1140, 272, 210, 24, DEO['fic503_pv'], '%.0f kg/h', 18, align='right')
ov.text('strip_l', 1140, 296, 210, 18, 'stripping steam', 12, align='right', color=MUTED)
ov.value('ffa_out_v', 1140, 324, 210, 30, DEO['at505_ffa'], '%.3f %%', 22, align='right', fontWeight='bold',
         bindings={'color': mp(v(DEO['at505_ffa']), [{'op': '>=', 'v': 0.08, 'out': ALARM}], INK)})
ov.text('ffa_out_l', 1140, 354, 210, 18, 'FFA out (AT-505)', 12, align='right', color=MUTED)
ov.value('hr_v', 1140, 384, 210, 24, DEO['e501_eff'], '%.0f %%', 18, align='right')
ov.text('hr_l', 1140, 408, 210, 18, 'heat recovery E-501', 12, align='right', color=MUTED)
# vapours to scrubber and vacuum
ov.line('vap1', [[1445, 150], [1445, 132], [1510, 132]], color=STEAM, sw=5)
ov.text('vap_t', 1450, 140, 80, 18, 'vapours ›', 11, color=MUTED)
ov.flow('dd3', [[1445, 520], [1445, 600], [1180, 600], [1180, 580]], RUN, RBD)
ov.flow('dd4', [[1140, 550], [1110, 550], [1110, 640], [1560, 640], [1560, 420], [1580, 420]], RUN, RBD)
# RBD
exchanger(ov, 'e801', 1580, 390, 70, 56, 'E-801', actions=go('rbd_storage'))
ov.flow('rb1', [[1650, 418], [1690, 418], [1690, 300], [1710, 300]], RUN, RBD)
vessel(ov, 'tk811', 1710, 180, 70, 180, RB['tk811_lt'], fill=RBD, label='TK-811', cone=False,
       actions=go('rbd_storage'))
vessel(ov, 'tk812', 1800, 180, 70, 180, RB['tk812_lt'], fill=RBD, label='TK-812', cone=False,
       actions=go('rbd_storage'))
ov.text('tk811_n', 1690, 364, 110, 18, 'TK-811', 12, align='center', fontWeight='bold')
ov.text('tk812_n', 1780, 364, 110, 18, 'TK-812', 12, align='center', fontWeight='bold')
ov.value('rbd_v', 1560, 470, 320, 30, RB['ft801'], '%.1f t/h', 22, align='right', fontWeight='bold')
ov.text('rbd_l', 1560, 500, 320, 18, 'RBD oil to storage (FT-801)', 12, align='right', color=MUTED)
ov.value('rbd_t', 1560, 524, 320, 24, RB['e801_tt'], '%.1f °C after cooler', 15, align='right',
         bindings={'color': mp(v(RB['e801_tt']), [{'op': '>=', 'v': 60, 'out': ALARM}], INK)})
ov.value('fad_v', 1560, 556, 320, 24, FADS['fad_kgh'], 'FAD %.0f kg/h', 15, align='right')
ov.text('ic_v', 1560, 584, 320, 22, '', 12, align='right', color=MUTED,
        bindings={'text': mp(v(IC['a']['step']), [{'op': '==', 'v': 1, 'out': 'ice condenser A in service'}],
                              'ice condenser B in service')})
# Key figures and utilities
ov.rect('kpi_panel', 30, 650, 920, 410)
ov.text('kpi_h', 50, 660, 600, 26, 'Key figures (now)', 16, fontWeight='bold')
kpis = [('Crude feed', CR['fic111_pv'], '%.1f t/h'), ('RBD oil', RB['ft801'], '%.1f t/h'),
        ('Refining loss', KPI['loss'], '%.2f %%'), ('FFA in → out', CR['at111_ffa'], '%.2f %%'),
        ('FFA reduction', KPI['ffa_red'], '%.1f %%'), ('Bleaching earth', KPI['be_t'], '%.1f kg/t'),
        ('Steam', KPI['steam_t'], '%.0f kg/t'), ('Electricity', KPI['kwh_t'], '%.1f kWh/t'),
        ('Deodoriser vacuum', DEO['c501_top'], '%.2f mbar'), ('Deodoriser temperature', DEO['tic502_pv'], '%.1f °C')]
for i, (lab, r, fmt) in enumerate(kpis):
    col, row = i % 2, i // 2
    x0, y0 = 50 + col * 450, 698 + row * 70
    ov.text(f'kpi{i}_l', x0, y0, 420, 22, lab, 14, color=MUTED)
    ov.value(f'kpi{i}_v', x0, y0 + 22, 190 if i == 3 else 420, 40, r, fmt, 30, fontWeight='bold')
ov.value('kpi3_out', 700, 698 + 70 + 22, 220, 40, DEO['at505_ffa'], '%.3f %%', 30, fontWeight='bold',
         bindings={'color': mp(v(DEO['at505_ffa']), [{'op': '>=', 'v': 0.08, 'out': ALARM}], INK)})
ov.rect('ut_panel', 970, 650, 920, 410)
ov.text('ut_h', 990, 660, 600, 26, 'Utilities', 16, fontWeight='bold')
ov.rows_of('ut', 990, 700, 420, [
    ('Steam header (B-901)', UT['steam_pt'], '%.1f bar'), ('Steam flow', UT['steam_tph'], '%.2f t/h'),
    ('Thermal oil supply (TH-902)', UT['to_sup'], '%.0f °C', 305), ('Heat to deodoriser', UT['to_kw'], '%.0f kW'),
    ('Cooling water (CT-903)', UT['cws'], '%.1f °C', 33), ('Brine to ice condensers', VAC['ch606_tt'], '%.1f °C'),
    ('Nitrogen purity (N2-905)', UT['n2_pur'], '%.2f %%'), ('Instrument air (AC-906)', UT['air'], '%.2f bar'),
    ('Refinery power (EM-907)', UT['kw'], '%.0f kW'), ('Energy meter', UT['kwh'], '%.0f kWh')],
    size=15, step=34, label_w=250)
trend(ov, 'ov_trend', 1430, 700, 440, 340, [DEO['c501_top']])
ov.add('ut_open', 'shape', 970, 650, 440, 410, shape='rect', fill='none', stroke='none', strokeWidth=0,
       label='Open utilities', actions=go('utilities'))
screens.append(ov)

# Pretreatment: crude receiving, degumming, bleaching ---------------------------------------
pt = Screen('pretreatment', 'Pretreatment')
header(pt, 'Crude receiving, acid degumming and bleaching')
card(pt, 'cr', 30, 84, 620, 980, 'Crude receiving', 'TK-101/TK-102 storage, TK-111 day tank, feed P-111')
for j, (pid, nm, lt, tt) in enumerate([('tk101', 'TK-101', CR['tk101_lt'], CR['tk101_tt']),
                                         ('tk102', 'TK-102', CR['tk102_lt'], CR['tk102_tt'])]):
    x0 = 60 + j * 170
    vessel(pt, pid, x0, 150, 120, 220, lt, fill=CRUDE, label=nm, cone=False)
    pt.text(f'{pid}_n', x0 - 10, 376, 140, 20, nm, 14, align='center', fontWeight='bold')
    pt.value(f'{pid}_l', x0 - 10, 398, 140, 20, lt, '%.1f %%', 14, align='center')
    pt.value(f'{pid}_t', x0 - 10, 418, 140, 20, tt, '%.1f °C', 14, align='center', color=MUTED)
pump(pt, 'p110', 400, 300, CR['p110_run'], 'P-110')
pt.flow('tr1', [[75, 370], [75, 446], [380, 446], [380, 322], [400, 322]], f'{v(CR["p110_run"])} >= 1', CRUDE, 5)
pt.line('tr1b', [[245, 370], [245, 446]], sw=5)
pt.flow('tr2', [[444, 322], [470, 322], [470, 160], [490, 160]], f'{v(CR["p110_run"])} >= 1', CRUDE, 5)
vessel(pt, 'tk111', 490, 150, 130, 300, CR['tk111_lt'], fill=CRUDE, label='TK-111')
pt.text('tk111_n', 320, 384, 160, 20, 'TK-111 day tank', 14, align='right', fontWeight='bold')
pt.value('tk111_l', 320, 406, 160, 20, CR['tk111_lt'], '%.1f %%', 14, align='right')
pt.value('tk111_t', 320, 426, 160, 20, CR['tk111_tt'], '%.1f °C', 14, align='right', color=MUTED)
pump(pt, 'p111', 420, 560, CR['p111_run'], 'P-111', CR['p111_trip'])
pt.flow('fd1', [[555, 450], [555, 582], [464, 582]], RUN, CRUDE, 5)
controller(pt, 'fic111', 60, 530, 'FIC-111', CR['fic111_pv'], CR['fic111_sp'], CR['fic111_cv'], '%.1f t/h',
           actions=FIC111, w=220)
pt.rows_of('crr', 60, 660, 560, [
    ('Crude FFA (AT-111)', CR['at111_ffa'], '%.2f %%'), ('After economiser E-111', CR['e111_tt'], '%.1f °C'),
    ('After steam heater E-112', CR['e112_tt'], '%.1f °C', 100), ('P-110 transfer', CR['p110_run'], 'RUN')],
    step=34)
trend(pt, 'cr_trend', 50, 810, 580, 240, [CR['tk111_lt']])
card(pt, 'dg', 670, 84, 560, 980, 'Acid degumming', 'Phosphoric acid, high-shear mixer, retention')
vessel(pt, 'tk201', 700, 150, 90, 150, DG['tk201_lt'], fill=EARTH, label='TK-201')
pt.text('tk201_n', 680, 304, 130, 20, 'TK-201 acid', 13, align='center', fontWeight='bold')
pt.value('tk201_l', 680, 322, 130, 20, DG['tk201_lt'], '%.0f %%', 13, align='center')
pump(pt, 'p201', 830, 238, CR['p111_run'], 'P-201')
pt.line('ac1', [[790, 260], [830, 260]], color=PIPE, sw=3)
pt.line('ac2', [[874, 260], [932, 260], [932, 330]], color=PIPE, sw=3)
pt.rect('m201', 900, 330, 64, 64, fill=BODY, stroke=STROKE, sw=2, radius=32, label='M-201')
pt.text('m201_t', 900, 330, 64, 64, 'M', 22, align='center', fontWeight='bold')
pt.text('m201_n', 880, 398, 104, 20, 'M-201 mixer', 12, align='center', fontWeight='bold')
pt.flow('dgf1', [[690, 362], [900, 362]], RUN, CRUDE, 5)
pt.text('dgf1_t', 690, 370, 150, 18, 'crude from E-112', 11, color=MUTED)
vessel(pt, 'r201', 1020, 180, 140, 300, DG['r201_lt'], fill=CRUDE, label='R-201')
pt.flow('dgf2', [[964, 362], [1020, 362]], RUN, CRUDE, 5)
pt.text('r201_n', 1000, 486, 180, 20, 'R-201 retention', 14, align='center', fontWeight='bold')
pt.rows_of('dgr', 700, 540, 500, [
    ('Acid dosing P-201', DG['p201_kgh'], '%.1f kg/h'), ('Acid dosage', DG['acid_pct'], '%.3f %%'),
    ('Retention temperature', DG['r201_tt'], '%.1f °C'), ('Retention time', DG['r201_min'], '%.0f min'),
    ('Retention level', DG['r201_lt'], '%.0f %%'), ('Acid tank', DG['tk201_lt'], '%.0f %%')], step=34)
trend(pt, 'dg_trend', 690, 810, 520, 240, [DG['p201_kgh']])
card(pt, 'bl', 1250, 84, 640, 980, 'Bleaching', 'Earth dosing, slurry, bleacher under vacuum', actions=B301)
vessel(pt, 'si301', 1280, 150, 100, 220, BL['si301_lt'], fill=EARTH, label='SI-301')
pt.text('si301_n', 1260, 376, 140, 20, 'SI-301 earth silo', 12, align='center', fontWeight='bold')
pt.value('si301_l', 1260, 396, 140, 20, BL['si301_lt'], '%.0f %%', 13, align='center',
         bindings={'color': mp(v(BL['si301_lt']), [{'op': '<=', 'v': 20, 'out': ALARM}], INK)})
pt.rect('sc301', 1380, 330, 90, 26, fill=BODY, stroke=STROKE, sw=2, radius=3, label='SC-301')
for i in range(5):
    pt.line(f'sc301_w{i}', [[1388 + i * 16, 334], [1398 + i * 16, 352]], color=STROKE, sw=2)
pt.text('sc301_n', 1370, 358, 110, 18, 'SC-301 screw', 11, align='center', fontWeight='bold')
vessel(pt, 't301', 1490, 300, 100, 150, BL['t301_lt'], fill=OIL, label='T-301')
pt.text('t301_n', 1470, 456, 140, 18, 'T-301 slurry', 12, align='center', fontWeight='bold')
pt.flow('blf0', [[1470, 343], [1490, 343]], RUN, EARTH, 4)
pt.flow('blf1', [[1590, 400], [1640, 400], [1640, 220], [1680, 220]], RUN, OIL, 5)
vessel(pt, 'b301', 1680, 160, 170, 340, BL['b301_lt'], fill=OIL, label='B-301', actions=B301)
pt.text('b301_n', 1660, 506, 210, 20, 'B-301 bleacher (vacuum)', 13, align='center', fontWeight='bold')
pt.value('b301_pv', 1690, 200, 150, 28, BL['b301_pt'], '%.0f mbar', 20, align='center', fontWeight='bold',
         bindings={'color': mp(v(BL['b301_pt']), [{'op': '>=', 'v': 120, 'out': ALARM}], INK)})
controller(pt, 'tic301', 1280, 540, 'TIC-301', BL['tic301_pv'], BL['tic301_sp'], BL['tic301_cv'], '%.1f °C',
           actions=B301, hi=115, w=220)
pt.rows_of('blr', 1520, 540, 350, [
    ('Earth dosing', BL['sc301_kgh'], '%.0f kg/h'), ('Earth dosage', BL['be_pct'], '%.2f %%'),
    ('Slurry temperature', BL['t301_tt'], '%.1f °C'), ('Sparge steam', BL['b301_steam'], '%.0f kg/h'),
    ('Contact time', BL['b301_min'], '%.0f min'), ('Bleacher level', BL['b301_lt'], '%.0f %%')], step=34,
    label_w=190)
trend(pt, 'bl_trend', 1270, 810, 600, 240, [BL['b301_pt']])
screens.append(pt)

# Filtration --------------------------------------------------------------------------------
fs = Screen('filtration', 'Filtration')
header(fs, 'Leaf filters F-401A/B (alternating) and polishing filter F-402')
for k, x in enumerate(['a', 'b']):
    f = LF[x]
    y0 = 84 + k * 330
    p = f'f{x}'
    fs.rect(f'{p}_card', 30, y0, 1860, 316)
    fs.text(f'{p}_n', 50, y0 + 10, 300, 30, f['name'], 22, fontWeight='bold')
    fs.value(f'{p}_cy', 200, y0 + 14, 220, 24, f['cycle'], 'cycle %05.0f', 14, color=MUTED)
    fs.text(f'{p}_st', 420, y0 + 12, 280, 28, 'IDLE', 13, align='center', fontWeight='bold', color='#ffffff',
            background=MUTED, bindings={'text': banner_expr(f['step'], LF_NAMES)})
    leaf_filter(fs, p, 60, y0 + 64, 620, 150, f, actions=lf_pop(x))
    motor(fs, f'{p}_vib', 690, y0 + 160, 40, f['vib'], label=f'{f["name"]} vibrator')
    fs.text(f'{p}_vib_t', 660, y0 + 202, 100, 18, 'vibrator', 11, align='center', color=MUTED)
    steps_bar(fs, f'{p}_prog', 50, y0 + 260, 700, f['step'], LF_NAMES, h=34, size=12)
    fs.rows_of(f'{p}_r', 780, y0 + 54, 380, [
        ('Differential pressure', f['dp'], '%.2f bar', 3.4), ('Filtrate flow', f['flow'], '%.1f m³/h'),
        ('Oil filtered this cycle', f['oil'], '%.1f m³'), ('Drying steam this cycle', f['blow'], '%.0f kg'),
        ('Vessel level', f['lt'], '%.0f %%'), ('Time in step', f['step_min'], '%.1f min')], step=36, label_w=220)
    bar_gauge(fs, f'{p}_dpbar', 1200, y0 + 80, 40, 210, f['dp'], 0, 5, limit=3.4, label='dP 0-5 bar')
    trend(fs, f'{p}_trend', 1280, y0 + 50, 590, 250, [f['dp']])
    fs.button(f'{p}_fp', 1750, y0 + 10, 120, 32, 'Faceplate', lf_pop(x), size=13)
fs.rect('pf_card', 30, 744, 920, 320)
fs.text('pf_n', 50, 754, 700, 30, 'F-402 polishing filter', 22, fontWeight='bold')
fs.text('pf_sub', 50, 784, 700, 20, 'Bag filter after the leaf filters; catches earth fines', 13, color=MUTED)
for i in range(2):
    fs.add(f'pf_h{i}', 'shape', 80 + i * 130, 830, 90, 170, shape='round_rect', radius=20, fill=BODY, stroke=STROKE,
           strokeWidth=2, label='F-402')
fs.text('pf_h0_t', 70, 1004, 110, 18, 'in service', 11, align='center', color=MUTED)
fs.text('pf_h1_t', 200, 1004, 110, 18, 'standby', 11, align='center', color=MUTED)
fs.rows_of('pfr', 360, 830, 480, [
    ('Differential pressure', FL['f402_dp'], '%.2f bar', 1.5), ('Bleached oil buffer TK-411', FL['tk411_lt'], '%.0f %%'),
    ('Buffer temperature', FL['tk411_tt'], '%.1f °C')], step=40, label_w=320, size=16)
bar_gauge(fs, 'pf_bar', 880, 840, 36, 190, FL['f402_dp'], 0, 2.5, limit=1.5)
trend(fs, 'pf_trend', 970, 744, 920, 320, [FL['f402_dp']])
screens.append(fs)

# Deodoriser ---------------------------------------------------------------------------------
dd = Screen('deodoriser', 'Deodoriser')
header(dd, 'Deodoriser / deacidifier and FAD scrubber')
dd.rect('dd_card', 30, 84, 1240, 980)
dd.text('dd_t', 50, 92, 800, 28, 'Deodoriser / deacidifier', 20, fontWeight='bold')
# heat recovery and heater
exchanger(dd, 'e501', 90, 640, 150, 110, 'E-501 heat recovery')
exchanger(dd, 'e502', 330, 640, 150, 110, 'E-502 final heater (thermal oil)', actions=TIC502)
dd.flow('o1', [[40, 700], [90, 700]], RUN, OIL)
dd.text('o1_t', 40, 676, 160, 18, 'bleached oil', 11, color=MUTED)
dd.flow('o2', [[240, 700], [330, 700]], RUN, OIL)
dd.flow('o3', [[480, 700], [540, 700], [540, 170], [600, 170]], RUN, OIL)
dd.value('e501_in', 70, 778, 190, 20, DEO['e501_in'], 'in %.1f °C', 13, align='center')
dd.value('e501_out', 70, 798, 190, 20, DEO['e501_out'], 'out %.1f °C', 13, align='center')
dd.value('e501_eff', 70, 818, 190, 20, DEO['e501_eff'], 'recovery %.0f %%', 13, align='center', color=MUTED)
controller(dd, 'tic502', 320, 780, 'TIC-502', DEO['tic502_pv'], DEO['tic502_sp'], DEO['tic502_cv'], '%.1f °C',
           actions=TIC502, hi=268, w=190)
# column with packing and retention trays
dd.add('c501', 'shape', 600, 140, 200, 380, shape='round_rect', radius=40, fill=BODY, stroke=STROKE, strokeWidth=2,
       label='C-501')
for i in range(3):
    yy = 190 + i * 100
    dd.rect(f'c501_pk{i}', 610, yy, 180, 60, fill='#e4e7eb', stroke=STROKE, sw=1, radius=0)
    for j in range(6):
        dd.line(f'c501_pk{i}_{j}', [[614 + j * 30, yy + 56], [636 + j * 30, yy + 4]], color=PIPE, sw=2)
dd.text('c501_n', 330, 140, 200, 24, 'C-501 packed column', 14, align='right', fontWeight='bold')
dd.add('d502', 'shape', 600, 540, 200, 260, shape='round_rect', radius=20, fill=OIL, fillBackground=BODY,
       fillPercent=0, stroke=STROKE, strokeWidth=2, label='D-502',
       bindings={'fillPercent': expr(f'clamp({v(DEO["d502_lt"])}, 0, 100)')})
for i in range(4):
    dd.line(f'd502_tr{i}', [[606, 590 + i * 50], [794, 590 + i * 50]], color=STROKE, sw=3)
dd.text('d502_n', 600, 804, 200, 22, 'D-502 retention trays', 14, align='center', fontWeight='bold')
dd.line('c_to_d', [[700, 520], [700, 540]], color=OIL, sw=6)
# stripping steam
dd.flow('st1', [[1000, 760], [840, 760], [840, 780], [800, 780]], RUN, STEAM, 4)
controller(dd, 'fic503', 860, 800, 'FIC-503 stripping steam', DEO['fic503_pv'], DEO['fic503_sp'], DEO['fic503_pv'],
           '%.0f kg/h', w=250)
dd.text('fic503_note', 860, 900, 250, 18, 'sparged into the trays and the column', 11, color=MUTED)
# vacuum and vapours
dd.line('vap', [[700, 140], [700, 104], [1280, 104], [1280, 450], [1340, 450]], color=STEAM, sw=6)
dd.text('vap_t', 1060, 108, 200, 18, 'vapours to SC-701 ›', 11, color=MUTED, align='right')
dd.value('top_p', 820, 150, 200, 40, DEO['c501_top'], '%.2f mbar', 30, fontWeight='bold', align='right',
         bindings={'color': mp(v(DEO['c501_top']), [{'op': '>=', 'v': 4, 'out': ALARM}], INK)})
dd.text('top_p_l', 820, 190, 200, 20, 'column top pressure', 12, align='right', color=MUTED)
dd.add('top_p_hit', 'shape', 820, 150, 200, 60, shape='rect', fill='none', stroke='none', strokeWidth=0,
       label='Vacuum', actions=VACFP)
dd.rows_of('ddr', 820, 240, 420, [
    ('Column top vapour', DEO['c501_top_tt'], '%.1f °C'), ('Packing dP', DEO['c501_dp'], '%.2f mbar'),
    ('Oil temperature TIC-502', DEO['tic502_pv'], '%.1f °C', 268), ('Retention trays', DEO['d502_tt'], '%.1f °C'),
    ('Retention time', DEO['d502_min'], '%.0f min'), ('Tray level', DEO['d502_lt'], '%.0f %%'),
    ('Deodorised oil out of E-501', DEO['e501_hot_out'], '%.1f °C')], step=34, label_w=250)
dd.rect('ffa_box', 820, 500, 420, 120, fill='#ffffff', stroke=STROKE, sw=1, radius=3, label='AT-505')
dd.text('ffa_box_t', 836, 506, 380, 22, 'AT-505 FFA of deodorised oil', 14, fontWeight='bold')
dd.value('ffa_box_v', 836, 532, 380, 46, DEO['at505_ffa'], '%.3f %%', 36, fontWeight='bold',
         bindings={'color': mp(v(DEO['at505_ffa']), [{'op': '>=', 'v': 0.08, 'out': ALARM}], INK)})
dd.value('ffa_box_spec', 836, 584, 380, 22, RCP['ffa_max'], 'specification ≤ %.3f %%', 13, color=MUTED)
dd.flow('rbd_out', [[600, 780], [570, 780], [570, 894], [60, 894], [60, 730], [90, 730]], RUN, RBD)
dd.text('rbd_out_t', 100, 898, 400, 18, 'deodorised oil back through E-501 to cooling', 11, color=MUTED)
trend(dd, 'dd_trend1', 50, 920, 590, 134, [DEO['tic502_pv']])
trend(dd, 'dd_trend2', 650, 920, 600, 134, [DEO['at505_ffa']])
# FAD scrubber
dd.rect('fad_card', 1290, 84, 600, 980)
dd.text('fad_t', 1310, 92, 560, 28, 'SC-701 fatty-acid distillate scrubber', 20, fontWeight='bold')
dd.text('fad_s', 1310, 120, 560, 20, 'Cooled FAD sprayed into the vapours; condensed fatty acids drain to TK-711',
        12, color=MUTED)
dd.add('sc701', 'shape', 1340, 160, 140, 360, shape='round_rect', radius=30, fill=BODY, stroke=STROKE, strokeWidth=2,
       label='SC-701')
dd.rect('sc701_pk', 1350, 260, 120, 90, fill='#e4e7eb', stroke=STROKE, sw=1, radius=0)
dd.line('sc701_vap', [[1410, 160], [1410, 150], [1860, 150]], color=STEAM, sw=6)
dd.text('sc701_vap_t', 1680, 156, 180, 18, 'to vacuum system ›', 11, color=MUTED)
dd.flow('fad1', [[1410, 520], [1410, 600], [1560, 600]], RUN, FAD, 5)
pump(dd, 'p701', 1560, 578, CR['p111_run'], 'P-701')
dd.flow('fad2', [[1604, 600], [1660, 600], [1660, 300]], RUN, FAD, 5)
exchanger(dd, 'e701', 1620, 220, 80, 70, 'E-701 cooler')
dd.flow('fad3', [[1660, 220], [1660, 190], [1500, 190], [1500, 250], [1480, 250]], RUN, FAD, 5)
vessel(dd, 'tk711', 1720, 640, 120, 220, FADS['tk711_lt'], fill=FAD, label='TK-711', cone=False)
dd.text('tk711_n', 1700, 866, 160, 20, 'TK-711 FAD', 13, align='center', fontWeight='bold')
dd.flow('fad4', [[1660, 600], [1780, 600], [1780, 640]], RUN, FAD, 4)
dd.rows_of('fadr', 1310, 640, 380, [
    ('Vapour out', FADS['sc701_tt'], '%.1f °C', 75), ('Scrubber dP', FADS['sc701_dp'], '%.2f mbar'),
    ('Circulation', FADS['p701_flow'], '%.1f m³/h'), ('Cooler outlet', FADS['e701_tt'], '%.1f °C'),
    ('FAD production', FADS['fad_kgh'], '%.0f kg/h'), ('Fatty acid content', FADS['fad_ffa'], '%.1f %%'),
    ('TK-711 level', FADS['tk711_lt'], '%.0f %%')], step=34, label_w=210)
trend(dd, 'fad_trend', 1310, 900, 560, 154, [FADS['fad_kgh']])
screens.append(dd)

# Vacuum ----------------------------------------------------------------------------------------
vs = Screen('vacuum', 'Vacuum system')
header(vs, 'Ice condensers, ejectors, condenser, vacuum pump')
vs.rect('vs_card', 30, 84, 1860, 600)
vs.text('vs_t', 50, 92, 900, 28, 'Vacuum system for C-501 (dry condensing)', 20, fontWeight='bold')
vs.value('vs_top', 1400, 92, 460, 50, DEO['c501_top'], '%.2f mbar', 40, fontWeight='bold', align='right',
         bindings={'color': mp(v(DEO['c501_top']), [{'op': '>=', 'v': 4, 'out': ALARM}], INK)})
vs.text('vs_top_l', 1400, 142, 460, 20, 'deodoriser column top pressure', 13, align='right', color=MUTED)
vs.button('vs_fp', 1740, 170, 120, 32, 'Faceplate', VACFP, size=13)
vs.line('vs_in', [[40, 250], [120, 250]], color=STEAM, sw=8)
vs.text('vs_in_t', 40, 226, 160, 18, 'from SC-701', 11, color=MUTED)
for k, x in enumerate(['a', 'b']):
    c = IC[x]
    x0 = 130 + k * 330
    vs.add(f'ic{x}', 'shape', x0, 180, 240, 330, shape='round_rect', radius=30, fill='#dfe6ee', fillBackground=BODY,
           fillPercent=0, stroke=STROKE, strokeWidth=2, label=c['name'], actions=VACFP,
           bindings={'fillPercent': expr(f'clamp({v(c["ice"])}, 0, 100)'),
                     'stroke': mp(v(c['step']), [{'op': '==', 'v': 1, 'out': INK}], STROKE)})
    for i in range(7):
        vs.line(f'ic{x}_tube{i}', [[x0 + 30 + i * 30, 200], [x0 + 30 + i * 30, 490]], color=WATER, sw=2, dash='dash')
    vs.text(f'ic{x}_n', x0, 516, 240, 22, c['name'], 15, align='center', fontWeight='bold')
    vs.text(f'ic{x}_st', x0, 540, 240, 24, 'STANDBY', 12, align='center', fontWeight='bold', color='#ffffff',
            background=MUTED, bindings={'text': banner_expr(c['step'], IC_NAMES, 'STANDBY'),
                                        'background': mp(v(c['step']), [{'op': '==', 'v': 1, 'out': DARK}], MUTED)})
    vs.value(f'ic{x}_tt', x0, 570, 240, 22, c['tt'], 'surface %.1f °C', 14, align='center')
    vs.value(f'ic{x}_ice', x0, 592, 240, 22, c['ice'], 'ice load %.0f %%', 14, align='center', color=MUTED)
    vs.line(f'ic{x}_feed', [[x0 - 10, 250], [x0, 250]], color=STEAM, sw=8)
vs.line('ic_hdr', [[120, 250], [120, 140], [450, 140], [450, 170]], color=STEAM, sw=6)
vs.line('ic_out', [[370, 450], [460, 450]], color=STEAM, sw=6)
vs.line('ic_out2', [[700, 450], [780, 450]], color=STEAM, sw=6)
# booster ejector
for pid, x0, nm in [('ej602', 800, 'EJ-602 booster'), ('ej604', 1260, 'EJ-604 2nd stage')]:
    vs.add(f'{pid}_body', 'shape', x0, 420, 180, 60, shape='polygon',
           points=[[0, 10], [70, 22], [110, 22], [180, 0], [180, 60], [110, 38], [70, 38], [0, 50]],
           fill=BODY, stroke=STROKE, strokeWidth=2, label=nm)
    vs.text(f'{pid}_n', x0, 486, 180, 20, nm, 13, align='center', fontWeight='bold')
    vs.line(f'{pid}_ms', [[x0 - 10, 360], [x0 + 30, 360], [x0 + 30, 425]], color=STEAM, sw=4)
    vs.text(f'{pid}_ms_t', x0 - 40, 336, 160, 18, 'motive steam', 11, color=MUTED)
vs.line('ej1', [[780, 450], [800, 450]], color=STEAM, sw=6)
vs.line('ej2', [[980, 450], [1040, 450]], color=STEAM, sw=6)
vs.add('bc603', 'shape', 1040, 260, 110, 300, shape='round_rect', radius=20, fill=BODY, stroke=STROKE, strokeWidth=2,
       label='BC-603')
for i in range(5):
    vs.line(f'bc603_w{i}', [[1050, 300 + i * 45], [1140, 300 + i * 45]], color=WATER, sw=3, dash='dash')
vs.text('bc603_n', 1020, 566, 150, 20, 'BC-603 condenser', 13, align='center', fontWeight='bold')
vs.line('bc_w_in', [[1150, 290], [1200, 290]], color=WATER, sw=4)
vs.line('bc_out', [[1150, 450], [1260, 450]], color=STEAM, sw=6)
vs.line('ej3', [[1440, 450], [1520, 450]], color=STEAM, sw=6)
motor(vs, 'vp605', 1520, 420, 60, VAC['vp605_run'], VAC['vp605_trip'], label='VP-605')
vs.text('vp605_n', 1480, 486, 140, 20, 'VP-605 vacuum pump', 12, align='center', fontWeight='bold')
vs.rows_of('vsr', 1620, 240, 250, [
    ('Booster steam pressure', VAC['ej602_pt'], '%.1f bar'), ('Booster steam', VAC['ej602_kgh'], '%.0f kg/h'),
    ('2nd stage steam', VAC['ej604_kgh'], '%.0f kg/h'), ('Condenser water in', VAC['bc603_in'], '%.1f °C'),
    ('Condenser water out', VAC['bc603_out'], '%.1f °C', 42), ('Brine supply', VAC['ch606_tt'], '%.1f °C'),
    ('Brine chiller', VAC['ch606_kw'], '%.0f kW')], size=13, step=30, label_w=160)
trend(vs, 'vs_trend0', 30, 700, 920, 360, [DEO['c501_top']])
trend(vs, 'vs_trend1', 970, 700, 450, 360, [IC['a']['tt']])
trend(vs, 'vs_trend2', 1440, 700, 450, 360, [VAC['ej602_pt']])
screens.append(vs)

# RBD & storage -----------------------------------------------------------------------------------
rs = Screen('rbd_storage', 'RBD & storage')
header(rs, 'RBD oil cooling, citric acid, polishing and storage under nitrogen')
rs.rect('rs_card', 30, 84, 1860, 600)
rs.text('rs_t', 50, 92, 900, 28, 'RBD oil run-down', 20, fontWeight='bold')
rs.flow('r0', [[40, 300], [120, 300]], RUN, RBD)
rs.text('r0_t', 40, 276, 200, 18, 'from E-501', 11, color=MUTED)
exchanger(rs, 'e801', 120, 250, 150, 100, 'E-801 RBD cooler')
rs.value('e801_v', 100, 380, 190, 26, RB['e801_tt'], '%.1f °C', 20, align='center', fontWeight='bold',
         bindings={'color': mp(v(RB['e801_tt']), [{'op': '>=', 'v': 60, 'out': ALARM}], INK)})
rs.flow('r1', [[270, 300], [480, 300]], RUN, RBD)
pump(rs, 'p802', 340, 180, CR['p111_run'], 'P-802 citric')
rs.line('cit', [[362, 224], [362, 296]], color=PIPE, sw=3)
rs.add('f802', 'shape', 480, 230, 100, 160, shape='round_rect', radius=20, fill=BODY, stroke=STROKE, strokeWidth=2,
       label='F-802')
rs.text('f802_n', 450, 396, 160, 20, 'F-802 polishing', 13, align='center', fontWeight='bold')
rs.value('f802_v', 450, 416, 160, 20, RB['f802_dp'], 'dP %.2f bar', 13, align='center')
rs.flow('r2', [[580, 300], [680, 300]], RUN, RBD)
rs.rect('ft801', 680, 280, 90, 40, fill='#ffffff', stroke=STROKE, sw=1, radius=3, label='FT-801')
rs.text('ft801_t', 680, 280, 90, 40, 'FT-801', 13, align='center', fontWeight='bold')
rs.value('ft801_v', 640, 326, 170, 26, RB['ft801'], '%.1f t/h', 20, align='center', fontWeight='bold')
R3 = [[770, 300], [900, 300], [900, 200], [1080, 200], [1080, 230]]
R4 = [[900, 300], [900, 200], [1440, 200], [1440, 230]]
rs.line('r3', R3)                     # both pipes first: they share a stretch
rs.line('r4', R4)
rs.line('r3_f', R3, color=RBD, sw=3, dash='dash', bindings={'visible': expr(f'{RUN} && {v(RB["run_tk811"])} >= 1')})
rs.line('r4_f', R4, color=RBD, sw=3, dash='dash', bindings={'visible': expr(f'{RUN} && {v(RB["run_tk811"])} < 1')})
for pid, nm, lt, tt, x0 in [('tk811', 'TK-811', RB['tk811_lt'], RB['tk811_tt'], 980),
                             ('tk812', 'TK-812', RB['tk812_lt'], RB['tk812_tt'], 1340)]:
    vessel(rs, pid, x0, 230, 200, 320, lt, fill=RBD, label=nm, cone=False)
    rs.text(f'{pid}_n', x0, 556, 200, 22, f'{nm} RBD oil', 15, align='center', fontWeight='bold')
    rs.value(f'{pid}_l', x0, 580, 200, 22, lt, '%.1f %%', 16, align='center',
             bindings={'color': mp(v(lt), [{'op': '>=', 'v': 90, 'out': ALARM}], INK)})
    rs.value(f'{pid}_t', x0, 602, 200, 22, tt, '%.1f °C', 14, align='center', color=MUTED)
rs.text('rd', 980, 630, 560, 22, '', 13, align='center', fontWeight='bold',
        bindings={'text': mp(v(RB['run_tk811']), [{'op': '>=', 'v': 1, 'out': 'Run-down to TK-811, TK-812 dispatching'}],
                             'Run-down to TK-812, TK-811 dispatching')})
rs.rows_of('rsr', 1600, 240, 270, [
    ('Citric acid', RB['citric'], '%.2f kg/h'), ('Citric dosage', RCP['citric'], '%.0f ppm'),
    ('Nitrogen blanket', RB['n2_mbar'], '%.1f mbar g'), ('RBD FFA (AT-505)', DEO['at505_ffa'], '%.3f %%', 0.08),
    ('Polishing filter dP', RB['f802_dp'], '%.2f bar', 1.5)], size=13, step=34, label_w=150)
trend(rs, 'rs_trend0', 30, 700, 620, 360, [RB['e801_tt']])
trend(rs, 'rs_trend1', 660, 700, 610, 360, [RB['tk811_lt']])
trend(rs, 'rs_trend2', 1280, 700, 610, 360, [RB['ft801']])
screens.append(rs)

# Utilities ------------------------------------------------------------------------------------------
ut = Screen('utilities', 'Utilities')
header(ut, 'Steam, thermal oil, cooling water, nitrogen, air, power')
blocks = [
    ('B-901 steam boiler', 'Stripping steam, ejectors, heaters', [
        ('Header pressure', UT['steam_pt'], '%.1f bar'), ('Steam flow', UT['steam_tph'], '%.2f t/h'),
        ('Steam meter', UT['steam_t'], '%.0f t')], [('B-901 burner', CR['p111_run'], UT['boiler_trip'])]),
    ('TH-902 thermal oil heater', 'E-502 final heater', [
        ('Supply', UT['to_sup'], '%.0f °C'), ('Return', UT['to_ret'], '%.0f °C'), ('Heat duty', UT['to_kw'], '%.0f kW'),
        ('Burner firing', UT['to_fire'], '%.0f %%'), ('Heat meter', UT['to_kwh'], '%.0f kWh')], []),
    ('CT-903 cooling water', 'E-801, E-701, BC-603', [
        ('Supply', UT['cws'], '%.1f °C'), ('Return', UT['cwr'], '%.1f °C')],
     [('P-903 cooling water pump', UT['cw_run'], UT['cw_trip'])]),
    ('N2-905 nitrogen', 'Tank blanketing, oil drying, packing', [
        ('Header pressure', UT['n2_pt'], '%.1f bar'), ('Purity', UT['n2_pur'], '%.2f %%')], []),
    ('AC-906 instrument air', 'Control valves, filter blow', [('Header', UT['air'], '%.2f bar')], []),
    ('EM-907 refinery meter', 'All electrical users', [
        ('Power', UT['kw'], '%.0f kW'), ('Energy', UT['kwh'], '%.0f kWh')], []),
]
for j, (title, used, vals, motors) in enumerate(blocks):
    col, row = j % 3, j // 3
    x0, y0 = 30 + col * 630, 84 + row * 330
    ut.rect(f'u{j}_card', x0, y0, 610, 316)
    ut.text(f'u{j}_n', x0 + 20, y0 + 10, 560, 30, title, 20, fontWeight='bold')
    ut.text(f'u{j}_used', x0 + 20, y0 + 40, 560, 22, f'Used by: {used}', 13, color=MUTED)
    for i, (lab, r, fmt) in enumerate(vals):
        ut.text(f'u{j}_{i}_l', x0 + 20, y0 + 72 + i * 40, 260, 34, lab, 16, color=MUTED)
        ut.value(f'u{j}_{i}_v', x0 + 280, y0 + 72 + i * 40, 300, 34, r, fmt, 22, align='right', fontWeight='bold')
    for i, (lab, run, trip) in enumerate(motors):
        yy = y0 + 256 + i * 50
        motor(ut, f'u{j}_m{i}', x0 + 20, yy, 40, run, trip, label=lab)
        ut.text(f'u{j}_m{i}_l', x0 + 76, yy + 6, 360, 28, lab, 15)
        ut.text(f'u{j}_m{i}_trip', x0 + 440, yy + 4, 150, 30, 'TRIP', 13, align='center', fontWeight='bold',
                color='#ffffff', background=ALARM, bindings={'visible': bind(trip), 'blink': bind(trip)})
for j, r in enumerate([UT['steam_tph'], UT['to_sup'], UT['kw']]):
    trend(ut, f'u_trend{j}', 30 + j * 630, 750, 610, 310, [r])
screens.append(ut)

# Alarms and trends --------------------------------------------------------------------------------
at = Screen('alarms_trends', 'Alarms & trends')
header(at, 'Annunciator of every alarmed tag, and process trends')
SCREEN_OF = [('tk1', 'pretreatment'), ('p11', 'pretreatment'), ('fic111', 'pretreatment'), ('e11', 'pretreatment'),
             ('tk201', 'pretreatment'), ('p201', 'pretreatment'), ('si301', 'pretreatment'), ('sc301', 'pretreatment'),
             ('b301', 'pretreatment'), ('tic301', 'pretreatment'), ('f40', 'filtration'), ('tk411', 'filtration'),
             ('tic502', 'deodoriser'), ('c501', 'deodoriser'), ('at505', 'deodoriser'), ('sc701', 'deodoriser'),
             ('tk711', 'deodoriser'), ('ej', 'vacuum'), ('bc', 'vacuum'), ('vp', 'vacuum'), ('ch606', 'vacuum'),
             ('e801', 'rbd_storage'), ('f802', 'rbd_storage'), ('tk81', 'rbd_storage'), ('rbd', 'rbd_storage')]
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
    x0, y0 = 30 + col * (tw + 6), 84 + row * (th + 6)
    target = next((sc for pre, sc in SCREEN_OF if t['key'].startswith(pre)), 'utilities')
    at.add(f'an{j}', 'shape', x0, y0, tw, th, shape='rect', stroke=PANEL_LINE, strokeWidth=1, fill='#ffffff',
           blinkFill='#ffffff', label=t['name'], actions=go(target),
           bindings={'fill': mp(sev, [{'op': '>=', 'v': 2, 'out': ALARM}, {'op': '>=', 'v': 1, 'out': WARN}], '#ffffff'),
                     'blink': expr(f'({sev}) >= 2')})
    short = (t['name'].replace(' temperature', ' temp.').replace(' pressure', ' press.')
             .replace('differential press.', 'dP').replace(' level', ' lvl'))
    at.text(f'an{j}_t', x0 + 6, y0 + 2, tw - 12, 24, short, 12, fontWeight='bold',
            bindings={'color': mp(sev, [{'op': '>=', 'v': 2, 'out': '#ffffff'}], INK)})
    unit = t['unit'].replace('%', '%%')
    fmt = {0: '%.0f', 1: '%.1f', 2: '%.2f'}.get(t['decimals'], '%.3f') + (f' {unit}' if unit else '')
    at.value(f'an{j}_v', x0 + 6, y0 + 24, tw - 12, 20, r, fmt, 12,
             bindings={'color': mp(sev, [{'op': '>=', 'v': 2, 'out': '#ffffff'}], MUTED)})
rows_used = (len(alarmed) + cols - 1) // cols
ty = 84 + rows_used * (th + 6) + 12
trends = [DEO['c501_top'], DEO['at505_ffa'], DEO['tic502_pv'], CR['fic111_pv'], LF['a']['dp'], LF['b']['dp'],
          BL['b301_pt'], UT['to_sup']]
trend_h = (1080 - ty - 30) // 2
for j, r in enumerate(trends):
    col, row = j % 4, j // 4
    trend(at, f'trend{j}', 30 + col * 470, ty + row * (trend_h + 10), 450, trend_h, [r])
screens.append(at)


# Popups ------------------------------------------------------------------------------------------------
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


# FIC-111 crude feed
s = Screen('fic111_faceplate', 'FIC-111 faceplate', kind='popup', w=560, h=470, x=680, y=200,
           title='FIC-111 crude feed flow', background=PANEL)
controller(s, 'fic', 20, 16, 'FIC-111', CR['fic111_pv'], CR['fic111_sp'], CR['fic111_cv'], '%.1f t/h', w=250)
s.rows_of('r', 290, 16, 250, [('Crude FFA', CR['at111_ffa'], '%.2f %%'), ('Day tank', CR['tk111_lt'], '%.0f %%'),
                              ('Feed pump', CR['p111_run'], 'RUN')], size=14, step=30, label_w=120)
entry(s, 'sp', 20, 130, 520, 'Feed setpoint (recipe value)', RCP['feed'], '%.1f t/h', 5, 40, 1)
trend(s, 'tr', 20, 180, 520, 200, [CR['fic111_pv']])
s.text('note', 20, 388, 380, 40, 'The simulation follows the setpoint: dosing, flows and loss move with it.', 12,
       color=MUTED, wrap=True)
s.button('close', 420, 410, 120, 40, 'Close', [{'do': 'close'}])
screens.append(s)

# TIC-502 deodoriser heater
MODE502 = internal('tic502_mode', 'TIC-502 mode (0 auto, 1 manual)', '', 0, 1, path='deodoriser/tic502/mode', decimals=0)
s = Screen('tic502_faceplate', 'TIC-502 faceplate', kind='popup', w=560, h=560, x=680, y=180,
           title='TIC-502 deodoriser final heater', background=PANEL)
controller(s, 'tic', 20, 16, 'TIC-502', DEO['tic502_pv'], DEO['tic502_sp'], DEO['tic502_cv'], '%.1f °C', hi=268, w=250)
s.rows_of('r', 290, 16, 250, [('Thermal oil in', UT['to_sup'], '%.0f °C'), ('Heat duty', UT['to_kw'], '%.0f kW'),
                              ('Trays', DEO['d502_tt'], '%.1f °C')], size=14, step=30, label_w=120)
entry(s, 'sp', 20, 130, 520, 'Temperature setpoint (recipe value)', RCP['dt'], '%.1f °C', 220, 270, 1)
trend(s, 'tr', 20, 180, 520, 200, [DEO['tic502_pv']])
s.text('hi', 20, 388, 520, 30, 'TEMPERATURE HIGH: cut the thermal-oil valve', 13, fontWeight='bold', color='#ffffff',
       background=ALARM, align='center', bindings={'visible': expr(f'{v(DEO["tic502_pv"])} >= 268')})
mode_buttons(s, 470, MODE502, None)
s.button('close', 420, 504, 120, 40, 'Close', [{'do': 'close'}])
screens.append(s)

# B-301 bleacher
s = Screen('b301_faceplate', 'B-301 faceplate', kind='popup', w=560, h=520, x=680, y=200,
           title='B-301 bleacher', background=PANEL)
controller(s, 'tic', 20, 16, 'TIC-301', BL['tic301_pv'], BL['tic301_sp'], BL['tic301_cv'], '%.1f °C', hi=115, w=250)
s.rows_of('r', 290, 16, 250, [('Pressure', BL['b301_pt'], '%.0f mbar', 120), ('Level', BL['b301_lt'], '%.0f %%'),
                              ('Contact time', BL['b301_min'], '%.0f min')], size=14, step=30, label_w=120)
entry(s, 'be', 20, 130, 520, 'Earth dosage (recipe value)', RCP['be'], '%.2f %%', 0, 3, 2)
entry(s, 'bt', 20, 172, 520, 'Bleaching temperature (recipe value)', RCP['bt'], '%.1f °C', 80, 120, 1)
trend(s, 'tr', 20, 220, 520, 220, [BL['b301_pt']])
s.button('close', 420, 464, 120, 40, 'Close', [{'do': 'close'}])
screens.append(s)

# Leaf filters
for x in ['a', 'b']:
    f = LF[x]
    s = Screen(f'f401{x}_faceplate', f'{f["name"]} faceplate', kind='popup', w=560, h=600, x=680, y=180,
               title=f'Leaf filter {f["name"]}', background=PANEL)
    s.text('st', 20, 12, 330, 32, 'IDLE', 20, fontWeight='bold', bindings={'text': banner_expr(f['step'], LF_NAMES)})
    s.value('cy', 360, 16, 180, 26, f['cycle'], 'cycle %05.0f', 15, align='right', color=MUTED)
    s.value('tm', 20, 46, 300, 24, f['step_min'], '%.1f min in this step', 14, color=MUTED)
    s.rows_of('r', 20, 80, 520, [('Differential pressure', f['dp'], '%.2f bar', 3.4), ('Filtrate flow', f['flow'], '%.1f m³/h'),
                                 ('Oil filtered this cycle', f['oil'], '%.1f m³'),
                                 ('Drying steam this cycle', f['blow'], '%.0f kg')], step=30)
    s.text('prog_h', 20, 206, 400, 22, 'Cycle', 14, fontWeight='bold')
    for i, name in enumerate(LF_NAMES[1:], start=1):
        yy = 230 + (i - 1) * 30
        s.add(f'p{i}', 'shape', 20, yy, 520, 26, shape='rect', stroke=PANEL_LINE, strokeWidth=1, fill='#ffffff',
              bindings={'fill': mp(v(f['step']), [{'op': '==', 'v': i, 'out': DARK}], '#ffffff')})
        s.text(f'p{i}_t', 30, yy, 360, 26, f'{i}  {name}', 13,
               bindings={'color': mp(v(f['step']), [{'op': '==', 'v': i, 'out': '#ffffff'}], INK)})
        s.text(f'p{i}_d', 390, yy, 140, 26, f'{dict(LF_STEPS)[name] // 60} min (sim)', 12, align='right',
               bindings={'color': mp(v(f['step']), [{'op': '==', 'v': i, 'out': '#ffffff'}], MUTED)})
    mode_buttons(s, 470, f['mode'], f['hold'])
    s.text('dp_hi', 20, 420, 520, 26, 'CAKE FULL: switch to the other filter', 13, fontWeight='bold', color='#ffffff',
           background=ALARM, align='center', bindings={'visible': expr(f'{v(f["dp"])} >= 3.4')})
    s.button('close', 420, 544, 120, 40, 'Close', [{'do': 'close'}])
    screens.append(s)

# Vacuum faceplate
s = Screen('vacuum_faceplate', 'Vacuum faceplate', kind='popup', w=560, h=560, x=680, y=180,
           title='Deodoriser vacuum', background=PANEL)
s.value('top', 20, 12, 520, 50, DEO['c501_top'], '%.2f mbar', 40, fontWeight='bold',
        bindings={'color': mp(v(DEO['c501_top']), [{'op': '>=', 'v': 4, 'out': ALARM}], INK)})
s.text('top_l', 20, 62, 520, 20, 'column top pressure; warning 4 mbar, critical 6 mbar', 12, color=MUTED)
s.rows_of('r', 20, 96, 520, [('IC-601A', IC['a']['tt'], '%.1f °C'), ('IC-601B', IC['b']['tt'], '%.1f °C'),
                             ('Booster motive steam', VAC['ej602_pt'], '%.1f bar'),
                             ('Brine supply', VAC['ch606_tt'], '%.1f °C'),
                             ('FFA out', DEO['at505_ffa'], '%.3f %%', 0.08)], step=30)
for k, x in enumerate(['a', 'b']):
    s.text(f'ic{x}_st', 150, 96 + k * 30, 170, 26, '', 12, fontWeight='bold',
           bindings={'text': banner_expr(IC[x]['step'], IC_NAMES, 'STANDBY')})
trend(s, 'tr', 20, 256, 520, 210, [DEO['c501_top']])
s.text('lost', 20, 474, 380, 30, 'VACUUM LOSS: divert RBD to rework', 13, fontWeight='bold', color='#ffffff',
       background=ALARM, align='center', bindings={'visible': expr(f'{v(DEO["c501_top"])} >= 4')})
s.button('close', 420, 504, 120, 40, 'Close', [{'do': 'close'}])
screens.append(s)

# Recipe
rc = Screen('recipe', 'Recipe', kind='popup', w=640, h=620, x=640, y=140, title='Feedstock / grade parameters',
            background=PANEL)
rc.text('h', 20, 10, 600, 26, 'Load a grade under Recipes; adjust single values here. The simulation follows them.', 13,
        color=MUTED, wrap=True)
rc.value('num', 20, 40, 600, 30, RCP['number'], 'Grade %.0f in use', 18, fontWeight='bold', fontFamily=None)
for j, (key, lab, fmt, lo, hi, dec) in enumerate([
        ('feed', 'Crude feed rate', '%.1f t/h', 5, 40, 1),
        ('ffa', 'Crude FFA (feedstock nominal)', '%.2f %%', 0, 10, 2),
        ('acid', 'Phosphoric acid dosage', '%.3f %%', 0, 0.3, 3),
        ('be', 'Bleaching earth dosage', '%.2f %%', 0, 3, 2),
        ('bt', 'Bleaching temperature', '%.1f °C', 80, 120, 1),
        ('dt', 'Deodoriser temperature', '%.1f °C', 220, 270, 1),
        ('strip', 'Stripping steam (% of feed)', '%.2f %%', 0.3, 3, 2),
        ('citric', 'Citric acid', '%.0f ppm', 0, 200, 0),
        ('ffa_max', 'RBD FFA specification', '%.3f %%', 0, 0.3, 3)]):
    entry(rc, key, 20, 84 + j * 50, 600, lab, RCP[key], fmt, lo, hi, dec)
rc.button('close', 500, 560, 120, 40, 'Close', [{'do': 'close'}])
screens.append(rc)

# Initial recipe values: the first recipe
first = RECIPES[0][3]
for t in tags:
    if t['device'] == 'internal' and t['key'] in first:
        t['base'] = float(first[t['key']])
    if t['device'] == 'internal' and t['key'] == 'rcp_number':
        t['base'] = 1.0


# 3D plant ---------------------------------------------------------------------
# Metres; x east, z south (the camera looks north). The line runs left to
# right: crude tanks, degumming, bleaching, leaf filters, deodoriser with its
# vacuum system, RBD storage; utilities in front.
def any_of(conds):
    return ' || '.join(f'({c})' for c in conds)


def st(run=None, trip=None, on=None):
    return s3.state_of(run, trip, on)


ON = f"{v(KPI['on_line'])} > 0"
sc = s3.Scene3D(SCENE, '3D plant', 'Physical refinery · Line 1 · 3D', devices=[DEV, 'internal'], overview=DEV,
                camera={'pos': [12, 44, 62], 'target': [10, 2, -2]})
sc.area('crude', 'Crude', -29, -3, 15, 16, screen='pretreatment', subtitle='TK-101, TK-102, TK-111',
        camera={'pos': [-22, 14, 18], 'target': [-29, 3, -3]})
sc.area('degumming', 'Degumming', -14, -3, 9, 12, screen='pretreatment', subtitle='acid, M-201, R-201',
        camera={'pos': [-10, 9, 10], 'target': [-14, 2, -3]})
sc.area('bleaching', 'Bleaching', -3.5, -3, 10, 12, screen='pretreatment', subtitle='SI-301, B-301',
        camera={'pos': [1, 11, 12], 'target': [-3.5, 3, -3]})
sc.area('filtration', 'Filtration', 10, -3, 11, 12, screen='filtration', subtitle='F-401A/B, F-402, TK-411',
        camera={'pos': [14, 9, 10], 'target': [10, 2, -3]})
sc.area('deodoriser', 'Deodoriser', 24, -3, 13, 14, screen='deodoriser', subtitle='E-501, E-502, C-501, SC-701',
        camera={'pos': [32, 16, 18], 'target': [24, 6, -3]})
sc.area('vacuum', 'Vacuum system', 37, -3, 10, 14, screen='vacuum', subtitle='ejectors, ice condensers',
        camera={'pos': [42, 10, 12], 'target': [37, 2.5, -3]})
sc.area('rbd', 'RBD oil storage', 51, -3, 14, 14, screen='rbd_storage', subtitle='E-801, TK-811, TK-812',
        camera={'pos': [57, 13, 16], 'target': [51, 3, -3]})
sc.area('utilities', 'Utilities', -4, 13, 40, 8, screen='utilities', subtitle='steam, thermal oil, cooling water, N2, air',
        camera={'pos': [0, 12, 32], 'target': [-4, 1.5, 13]})

PY = 0.7   # process pipe height
FEED_ON = f"{v(CR['p111_run'])} > 0"
# Crude
for key, x, name in (('tk101', -33, 'TK-101 crude'), ('tk102', -26.5, 'TK-102 crude')):
    lt, tt = CR[f'{key}_lt'], CR[f'{key}_tt']
    sc.model(key, 'tank', x, -7, 5.6, 5.6, 9, label=name, sensors=[lt, tt],
             bindings={'level': s3.bind(lt), 'value': s3.bind(lt), 'value2': s3.bind(tt)},
             format='%.0f %%', format2='%.1f °C', color=s3.CRUDE)
sc.model('p110', 'pump', -29.5, -2.2, 1.6, 0.7, minor=True, label='P-110', sensors=[CR['p110_run']], bindings={'state': st(CR['p110_run'])})
sc.pipe('crude_xfer', [[-33, PY, -4.1], [-33, PY, -2.2], [-30.3, PY, -2.2]], flow=s3.expr(f"{v(CR['p110_run'])} > 0"), color=s3.CRUDE)
sc.pipe('crude_xfer2', [[-28.7, 0.9, -2.2], [-27.5, 0.9, -2.2], [-27.5, 0.9, 1.4], [-29.2, 0.9, 1.4]],
        flow=s3.expr(f"{v(CR['p110_run'])} > 0"), color=s3.CRUDE)
fic = s3.popup('fic111_faceplate')
sc.model('tk111', 'tank', -31, 2, 3.4, 3.4, 6, label='TK-111 day tank', sensors=[CR['tk111_lt'], CR['tk111_tt']], actions=fic,
         bindings={'level': s3.bind(CR['tk111_lt']), 'value': s3.bind(CR['tk111_lt']), 'value2': s3.bind(CR['tk111_tt'])},
         format='%.0f %%', format2='%.1f °C', color=s3.CRUDE)
sc.model('p111', 'pump', -26.5, 4.6, 1.8, 0.8, minor=True, label='P-111', sensors=[CR['p111_run'], CR['p111_trip'], CR['fic111_pv']],
         actions=fic, bindings={'state': st(CR['p111_run'], CR['p111_trip']), 'value': s3.bind(CR['fic111_pv'])},
         format='%.1f t/h')
sc.model('e111', 'heat_exchanger', -22, 4.6, 3.6, 1.2, 1.5, minor=True, label='E-111 / E-112', sensors=[CR['e112_tt']],
         bindings={'value': s3.bind(CR['e112_tt'])}, format='%.1f °C')
sc.pipe('crude_feed', [[-29.3, PY, 2], [-29.3, PY, 4.6], [-27.4, PY, 4.6]], flow=s3.expr(FEED_ON), color=s3.CRUDE)
sc.pipe('crude_heat', [[-25.6, 1.0, 4.6], [-23.8, 1.0, 4.6]], flow=s3.expr(FEED_ON), color=s3.CRUDE)
# Degumming
sc.model('tk201', 'tank', -16.5, -7, 1.8, 1.8, 2.6, minor=True, label='TK-201 acid', sensors=[DG['tk201_lt']],
         bindings={'level': s3.bind(DG['tk201_lt']), 'value': s3.bind(DG['p201_kgh'])}, format='%.1f kg/h', color=s3.ACID)
sc.model('m201', 'pump', -16, 1.5, 1.6, 0.8, minor=True, label='M-201 mixer', sensors=[DG['m201_run']], bindings={'state': st(DG['m201_run'])})
sc.model('r201', 'tank', -12, -3, 2.8, 2.8, 5.5, label='R-201', bottom='cone', legs=True,
         sensors=[DG['r201_tt']], bindings={'level': s3.bind(DG['r201_lt']), 'value': s3.bind(DG['r201_tt']),
                                           'value2': s3.bind(DG['r201_min'])}, format='%.1f °C', format2='%.0f min', color=s3.CRUDE)
sc.pipe('acid_dose', [[-16.5, 0.4, -6.1], [-16.5, 0.4, 0.6], [-16.5, 0.8, 1.2]], size=0.06,
        flow=s3.expr(f"{v(DG['p201_kgh'])} > 1"), color=s3.ACID)
sc.pipe('to_mixer', [[-20.2, 1.0, 4.6], [-18, 1.0, 4.6], [-18, 1.0, 1.5], [-16.8, 1.0, 1.5]], flow=s3.expr(FEED_ON), color=s3.CRUDE)
sc.pipe('to_r201', [[-15.2, 0.95, 1.5], [-12, 0.95, 1.5], [-12, 0.95, -1.4], [-12, 1.2, -1.4]], flow=s3.expr(FEED_ON), color=s3.CRUDE)
# Bleaching
b301 = s3.popup('b301_faceplate')
sc.model('si301', 'silo', -6.5, -7.5, 2.6, 2.6, 8.5, label='SI-301 earth', sensors=[BL['si301_lt'], BL['sc301_kgh']],
         bindings={'level': s3.bind(BL['si301_lt']), 'value': s3.bind(BL['sc301_kgh'])}, format='%.0f kg/h', color=s3.EARTH)
sc.model('t301', 'tank', -6.5, -1.5, 2, 2, 3, minor=True, label='T-301 slurry', agitator=True, sensors=[BL['t301_tt']],
         bindings={'level': s3.bind(BL['t301_lt']), 'state': st(BL['t301_agit']), 'value': s3.bind(BL['t301_tt'])},
         format='%.1f °C', color='#b49a62')
sc.model('b301', 'tank', -1.5, -3, 3.6, 3.6, 8.5, label='B-301 bleacher', bottom='cone', legs=True, agitator=True,
         sensors=[BL['b301_pt'], BL['tic301_pv']], actions=b301,
         bindings={'level': s3.bind(BL['b301_lt']), 'state': st(on=ON), 'value': s3.bind(BL['tic301_pv']),
                   'value2': s3.bind(BL['b301_pt'])}, format='%.1f °C', format2='%.0f mbar', color='#b49a62')
sc.pipe('earth_feed', [[-6.5, 2.4, -6.2], [-6.5, 3.2, -6.2], [-6.5, 3.2, -1.5]], size=0.12,
        flow=s3.expr(f"{v(BL['sc301_kgh'])} > 1"), color=s3.EARTH)
sc.pipe('to_slurry', [[-12, 0.5, -3.0], [-9.5, 0.5, -3.0], [-9.5, 0.5, 0.2], [-6.5, 0.5, 0.2], [-6.5, 0.5, -0.6]],
        flow=s3.expr(FEED_ON), color=s3.CRUDE)
sc.pipe('to_bleacher', [[-5.6, 0.6, -1.5], [-4.2, 0.6, -1.5], [-4.2, 7.6, -1.5], [-2, 7.6, -1.5], [-2, 7.6, -2.6]],
        flow=s3.expr(FEED_ON), color='#b49a62')
# Leaf filters, polishing filter, buffer tank
FILTERING = any_of(f"{v(LF[x]['step'])} == 3" for x in 'ab')
for k, x in enumerate('ab'):
    f = LF[x]
    fx = 6.5 + k * 4
    sc.model(f'f401{x}', 'leaf_filter', fx, -6, 2.8, 2.8, 6, label=f['name'], sensors=[f['dp']],
             actions=s3.popup(f'f401{x}_faceplate'),
             bindings={'level': s3.bind(f['lt']), 'state': s3.expr(f"{v(f['step'])} == 3 ? \"running\" : \"stopped\""),
                       'value': s3.names_of(f['step'], [n.split(' (')[0] for n in LF_NAMES], 'Idle'),
                       'value2': s3.bind(f['dp'])}, format2='dP %.2f bar', color='#c4a95e')
    sc.pipe(f'f401{x}_in', [[fx, 0.45, -1.6], [fx, 0.45, -4.0], [fx, 1.0, -4.6]], size=0.12,
            flow=s3.expr(f"{v(f['step'])} >= 1 && {v(f['step'])} <= 3"), color='#b49a62')
    sc.pipe(f'f401{x}_out', [[fx + 1.0, 5.6, -6], [fx + 1.6, 5.6, -6], [fx + 1.6, 5.6, -9.4], [14, 5.6, -9.4]], size=0.11,
            flow=s3.expr(f"{v(f['step'])} == 3"), color=s3.OIL)
sc.pipe('to_filters', [[-1.5, 0.6, -4.5], [-1.5, 0.45, -0.9], [4, 0.45, -0.9], [4, 0.45, -1.6], [10.5, 0.45, -1.6]],
        flow=s3.expr(FILTERING), color='#b49a62')
sc.model('f402', 'leaf_filter', 11.5, 2, 1.1, 1.1, 2.2, minor=True, label='F-402 polish', sensors=[FL['f402_dp']],
         bindings={'value': s3.bind(FL['f402_dp'])}, format='dP %.2f bar')
sc.model('tk411', 'tank', 14.5, -3, 3, 3, 5.5, label='TK-411 bleached', sensors=[FL['tk411_lt']],
         bindings={'level': s3.bind(FL['tk411_lt']), 'value': s3.bind(FL['tk411_lt']), 'value2': s3.bind(FL['tk411_tt'])},
         format='%.0f %%', format2='%.1f °C', color=s3.OIL)
sc.pipe('to_buffer', [[14, 5.6, -9.4], [14.5, 5.6, -9.4], [14.5, 5.6, -3.6]], flow=s3.expr(FILTERING), color=s3.OIL)
# Deodoriser
tic = s3.popup('tic502_faceplate')
sc.model('e501', 'heat_exchanger', 20, 2, 4.4, 1.3, 1.6, minor=True, label='E-501 recovery', sensors=[DEO['e501_hot_out']],
         bindings={'value': s3.bind(DEO['e501_eff'])}, format='%.0f %% recovered')
sc.model('e502', 'heat_exchanger', 20, 4.4, 4.4, 1.3, 1.6, label='E-502 heater', sensors=[DEO['tic502_pv']], actions=tic,
         bindings={'value': s3.bind(DEO['tic502_pv'])}, format='%.1f °C')
sc.model('c501', 'column', 25, -4, 3.4, 3.4, 18, label='C-501 deodoriser', sensors=[DEO['c501_top'], DEO['tic502_pv'], DEO['at505_ffa']],
         actions=tic, bindings={'state': st(on=ON), 'value': s3.bind(DEO['c501_top']), 'value2': s3.bind(DEO['at505_ffa'])},
         format='%.2f mbar', format2='FFA %.3f %%')
sc.model('sc701', 'column', 29.5, -7.5, 2, 2, 11, label='SC-701 FAD scrubber', sensors=[FADS['sc701_tt']],
         bindings={'value': s3.bind(FADS['sc701_tt'])}, format='%.1f °C', platformEvery=5)
sc.model('tk711', 'tank', 30, 0.5, 2.2, 2.2, 3.4, minor=True, label='TK-711 FAD', sensors=[FADS['tk711_lt']],
         bindings={'level': s3.bind(FADS['tk711_lt']), 'value': s3.bind(FADS['fad_kgh'])}, format='%.0f kg/h', color='#9c8a5a')
sc.pipe('to_e501', [[14.5, 0.5, -1.4], [14.5, 0.5, 2], [17.8, 0.5, 2]], flow=s3.expr(ON), color=s3.OIL)
sc.pipe('e501_e502', [[22.2, 1.0, 2], [23, 1.0, 2], [23, 1.0, 4.4], [22.2, 1.0, 4.4]], flow=s3.expr(ON), color=s3.OIL)
sc.pipe('to_column', [[17.8, 1.0, 4.4], [16.8, 1.0, 4.4], [16.8, 16.5, 4.4], [25, 16.5, 4.4], [25, 16.5, -2.6]],
        flow=s3.expr(ON), color='#d4b866')
sc.pipe('vapours', [[25, 18.2, -4], [25, 19.2, -4], [29.5, 19.2, -4], [29.5, 19.2, -7.5], [29.5, 11.3, -7.5]],
        size=0.35, flow=s3.expr(ON), color=s3.VAPOUR)
sc.pipe('fad_out', [[30.3, 0.4, -6.6], [30.3, 0.4, -0.7]], size=0.1, flow=s3.expr(f"{v(FADS['p701_flow'])} > 1"), color='#9c8a5a')
# Vacuum system
vac = s3.popup('vacuum_faceplate')
sc.model('bc603', 'column', 34.5, -7.5, 1.8, 1.8, 9, label='BC-603 condenser', sensors=[VAC['bc603_out']], actions=vac,
         bindings={'value': s3.bind(VAC['bc603_out'])}, format='CW out %.1f °C', platformEvery=4.5)
sc.pipe('scrubber_vac', [[29.5, 11.3, -7.6], [29.5, 11.8, -7.6], [34.5, 11.8, -7.6], [34.5, 9.3, -7.6]], size=0.3,
        flow=s3.expr(ON), color=s3.VAPOUR)
for k, x in enumerate('ab'):
    c = IC[x]
    sc.model(f'ic601{x}', 'vessel_h', 38, -4 + k * 2.6, 4.2, 1.8, 2.4, label=c['name'], sensors=[c['tt']], actions=vac,
             bindings={'state': s3.expr(f"{v(c['step'])} == 1 ? \"running\" : \"stopped\""),
                       'value': s3.names_of(c['step'], IC_NAMES, 'Standby'), 'value2': s3.bind(c['ice'])},
             format2='ice %.0f %%', lamp=True)
sc.model('vp605', 'pump', 37.5, 3.6, 2.2, 1.2, 1.2, minor=True, label='VP-605 vacuum pump', sensors=[VAC['vp605_run'], VAC['vp605_trip']],
         actions=vac, bindings={'state': st(VAC['vp605_run'], VAC['vp605_trip']), 'value': s3.bind(DEO['c501_top'])},
         format='%.2f mbar')
sc.model('ch606', 'compressor', 41.5, -6.5, 3, 1.8, 2, label='CH-606 brine', sensors=[VAC['ch606_tt']],
         bindings={'state': st(on=ON), 'value': s3.bind(VAC['ch606_tt'])}, format='%.1f °C')
sc.pipe('ej602', [[34.5, 8.6, -6.6], [34.5, 8.6, -3.0], [36, 8.6, -3.0], [36, 2.4, -3.0]], size=0.25,
        flow=s3.expr(f"{v(VAC['ej602_kgh'])} > 10"), color=s3.STEAM)
sc.pipe('brine', [[40.2, 1.8, -6.5], [40.2, 1.8, -2.4], [40.0, 1.8, -2.4]], size=0.1, flow=s3.expr(ON), color=s3.CHILLED)
# RBD oil
rb_flow = f"{v(RB['ft801'])} > 1"
sc.model('e801', 'heat_exchanger', 46, 3, 3.6, 1.2, 1.5, minor=True, label='E-801 cooler', sensors=[RB['e801_tt']],
         bindings={'value': s3.bind(RB['e801_tt'])}, format='%.1f °C')
sc.model('f802', 'leaf_filter', 46, 0, 1.1, 1.1, 2.2, minor=True, label='F-802', sensors=[RB['f802_dp']],
         bindings={'value': s3.bind(RB['ft801'])}, format='%.1f t/h')
for key, x, run_expr in (('tk811', 49.5, f"{v(RB['run_tk811'])} > 0"), ('tk812', 55, f"{v(RB['run_tk811'])} < 1")):
    sc.model(key, 'tank', x, -6, 5, 5, 9, label=key.upper().replace('TK', 'TK-') + ' RBD', sensors=[RB[f'{key}_lt']],
             bindings={'level': s3.bind(RB[f'{key}_lt']), 'value': s3.bind(RB[f'{key}_lt']), 'value2': s3.bind(RB[f'{key}_tt'])},
             format='%.0f %%', format2='%.1f °C', color='#e0cf8f')
    sc.pipe(f'{key}_in', [[47.5, 0.5, 0], [x, 0.5, 0], [x, 0.5, -3.5]], flow=s3.expr(f'{rb_flow} && {run_expr}'), color='#e0cf8f')
sc.pipe('rbd_out', [[25, 0.6, -2.3], [25, 0.6, 6.2], [44, 0.6, 6.2], [44, 1.0, 3], [44.2, 1.0, 3]], flow=s3.expr(rb_flow),
        color='#e0cf8f')
sc.pipe('e801_f802', [[47.8, 1.0, 3], [48.4, 1.0, 3], [48.4, 1.0, 0.6], [46.6, 1.0, 0.6]], flow=s3.expr(rb_flow), color='#e0cf8f')
# Utilities
sc.model('b901', 'boiler', -20, 13, 6.5, 2.6, 3, label='B-901 steam', sensors=[UT['steam_pt'], UT['boiler_trip']],
         bindings={'state': st(on=ON, trip=UT['boiler_trip']), 'value': s3.bind(UT['steam_pt']), 'value2': s3.bind(UT['steam_tph'])},
         format='%.1f bar', format2='%.2f t/h')
sc.model('th902', 'boiler', -11, 13, 5.5, 2.4, 2.8, label='TH-902 thermal oil', sensors=[UT['to_sup']],
         bindings={'state': s3.expr(f"{v(UT['to_fire'])} > 1 ? \"running\" : \"stopped\""), 'value': s3.bind(UT['to_sup']),
                   'value2': s3.bind(UT['to_kw'])}, format='%.0f °C', format2='%.0f kW')
sc.model('ct903', 'cooling_tower', -1.5, 13, 6, 4, 4.6, label='CT-903 cooling tower', count=2, sensors=[UT['cws'], UT['cw_trip']],
         bindings={'state': st(UT['cw_run'], UT['cw_trip']), 'value': s3.bind(UT['cws'])}, format='%.1f °C')
sc.model('p903', 'pump', 3.6, 13.8, 1.8, 0.8, minor=True, label='P-903', sensors=[UT['cw_run'], UT['cw_trip']],
         bindings={'state': st(UT['cw_run'], UT['cw_trip'])})
sc.model('n2905', 'cabinet', 8, 13, 3, 1.4, 2.2, minor=True, label='N2-905 nitrogen', sensors=[UT['n2_pur']],
         bindings={'state': st(on=ON), 'value': s3.bind(UT['n2_pur'])}, format='%.2f %%')
sc.model('ac906', 'compressor', 12.5, 13, 2.6, 1.4, 1.7, minor=True, label='AC-906 air', sensors=[UT['air']],
         bindings={'state': s3.expr(f"{v(UT['air'])} > 5 ? \"running\" : \"stopped\""), 'value': s3.bind(UT['air'])},
         format='%.2f bar')
sc.pipe('steam_hdr', [[-17.5, 3.4, 13], [-17.5, 5.2, 13], [-17.5, 5.2, 8.5], [34, 5.2, 8.5], [34, 5.2, -6.6]],
        size=0.2, flow=s3.expr(f"{v(UT['steam_tph'])} > 0.2"), color=s3.STEAM)
sc.pipe('thermal_oil', [[-9, 3.0, 13], [-9, 4.4, 13], [-9, 4.4, 7.4], [20, 4.4, 7.4], [20, 2.0, 5.1]],
        size=0.16, flow=s3.expr(f"{v(UT['to_fire'])} > 1"), color='#b5764a')
sc.pipe('cw_hdr', [[4.4, 0.95, 13.8], [5.2, 0.95, 13.8], [5.2, 3.6, 13.8], [5.2, 3.6, 9.6], [33, 3.6, 9.6], [33, 3.6, -7.5], [33.6, 3.6, -7.5]],
        size=0.2, flow=s3.expr(f"{v(UT['cw_run'])} > 0"), color=s3.WATER)
sc.kpi('k_feed', 'Crude feed', CR['fic111_pv'], 't/h', '%.1f')
sc.kpi('k_rbd', 'RBD oil', RB['ft801'], 't/h', '%.1f')
sc.kpi('k_ffa', 'FFA out', DEO['at505_ffa'], '%', '%.3f')
sc.kpi('k_vac', 'Column top', DEO['c501_top'], 'mbar', '%.2f')
sc.kpi('k_power', 'Power', UT['kw'], 'kW', '%.0f')

doc = {
    'format': 'voltrus-project/1',
    'modbus_devices': [{
        'id': DEV, 'name': 'Refinery PLC (simulated)', 'ip': '127.0.0.1', 'port': 502, 'unit_id': 1,
        'interval_ms': 1000, 'endianness': 'big', 'enabled': True, 'registers': registers,
    }],
    'sim_profiles': [{'name': SIM, 'data_type': 'registers', 'config': sim}],
    'tags': tags,
    'screens': [s.doc() for s in screens] + [sc.doc(Screen.count + 1)],
    'recipes': [{'name': nm, 'category': 'Physical refinery', 'device_id': 'internal', 'version': 1,
                 'description': desc, 'values': {**vals, 'rcp_number': num}} for nm, num, desc, vals in RECIPES],
}

HEADER = """\
# Voltrus industry template: edible-oil physical refinery (docs/templates.md).
# Generated by templates/tools/physical_refinery.py; edit the generator, not this file.
# Equipment, tag names, screens and figures are invented from general process
# knowledge. The plant is simulated (device `refinery`, simulation profile
# `physical-refinery`); the recipe tags move the simulation.
"""

class NoAliases(yaml.SafeDumper):
    """Write a shared value out each time (no &anchors in the project file)."""

    def ignore_aliases(self, data):
        return True


for d_ in doc['screens']:
    if d_['id'] in AREA_3D:
        s3.link_2d(d_, SCENE, AREA_3D[d_['id']])

if __name__ == '__main__':
    out = sys.argv[1] if len(sys.argv) > 1 else OUT
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with open(out, 'w') as fh:
        fh.write(HEADER)
        yaml.dump(doc, fh, Dumper=NoAliases, sort_keys=False, allow_unicode=True, width=140, default_flow_style=None)
    n_rows = sum(len(s.rows) for s in screens)
    n_alarms = sum(1 for t in tags if t.get('alarm'))
    print(f'{out}: {len(tags)} tags ({n_alarms} alarmed), {len(registers)} registers, {len(screens)} screens, '
          f'{n_rows} parts')
