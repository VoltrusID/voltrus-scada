#!/usr/bin/env python3
"""Generate templates/dry-fractionation/project.yaml.

An original Voltrus industry template: a generic edible-oil dry fractionation
plant (feed/melt tank, six batch crystallisers, three membrane filter presses,
olein and stearin tanks, utilities). Equipment names, tag keys, screens and
numbers are invented from general process knowledge (docs/templates.md).

Run from the repository root:  python3 templates/tools/dry_fractionation.py
Needs PyYAML.
"""
import json
import os
import re
import sys

import yaml

import scene3d as s3

OUT = os.path.join(os.path.dirname(__file__), '..', 'dry-fractionation', 'project.yaml')

DEV = 'frac'                 # the Modbus device (simulated) and the overview screen
SIM = 'dry-fractionation'    # simulation profile
CRS = [101, 102, 103, 104, 105, 106]
PRESSES = ['a', 'b', 'c']

# The crystalliser program (seconds). The simulation runs time-compressed: a
# batch takes 36 minutes instead of the 6 to 12 hours of a real plant, so a
# demo shows whole batches; recipe values are real-plant values.
CR_STEPS = [
    # (name, seconds)
    ('Fill', 180),
    ('Heat', 180),
    ('Cool 1 (cooling water)', 600),
    ('Cool 2 (chilled water)', 600),
    ('Hold (crystal growth)', 240),
    ('Filtration', 360),
]
CR_T = sum(d for _, d in CR_STEPS)            # 2160 s
CR_STAGGER = CR_T // len(CRS)                 # a crystalliser starts every 6 min
FP_STEPS = [
    ('Fill & filtration', 360),
    ('Squeeze', 300),
    ('Core blow', 120),
    ('Cake discharge', 180),
    ('Close & ready', 120),
]
FP_T = sum(d for _, d in FP_STEPS)            # 1080 s
assert FP_T * len(PRESSES) == CR_T * len(PRESSES) // 2
# A fixed reference, a multiple of both cycles, so batch numbers increase at
# the start of a fill (2026-12-01 00:00 UTC rounded down).
EPOCH = (1796083200 // CR_T) * CR_T
assert EPOCH % FP_T == 0
BATCH_T = 30.0                                 # t of feed per crystalliser batch

STAGE = '#dcdfe3'
PANEL = '#eceef1'
PANEL_LINE = '#c4c9cf'
STROKE = '#4a5059'
PIPE = '#9aa1a9'
BODY = '#f5f6f8'
DARK = '#4a5059'
MUTED = '#5b636e'
INK = '#1f2328'
OIL = '#c9ab5a'        # muted product colour (ISA-101: colour sparingly)
STEARIN = '#d8cfb4'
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
         'path': path}
    source_config = dict(cfg or {})
    if history is not None:
        source_config['history_deadband'] = history
    if source_config:
        t['source_config'] = source_config
    if alarm:
        t['alarm'] = alarm
    tags.append(t)
    if sim_spec is not None:
        sim[key] = sim_spec
    return ref(key)


def internal(key, name, unit, lo, hi, *, path, decimals=1, write_min=None, write_max=None):
    tags.append({'key': key, 'device': 'internal', 'name': name, 'unit': unit, 'min': float(lo), 'max': float(hi),
                 'decimals': decimals, 'source_type': 'internal', 'path': path,
                 'write': {'writable': True, 'min': float(lo if write_min is None else write_min),
                           'max': float(hi if write_max is None else write_max)}})
    return ref(key, 'internal')


def seq(segments, phase=0, **extra):
    return {'wave': 'sequence', 'segments': segments, 'phase': phase, **extra}


def steps_of(program, values):
    """Segments that hold one value per step of `program` ([(name, s)])."""
    return [[d, v, v] for (_, d), v in zip(program, values)]


# Recipe values the simulation follows (internal tags): a loaded recipe moves
# the temperatures of the program, the agitator speed and the squeeze pressure.
# Step times stay fixed: the program runs on the wall clock, so a new duration
# would jump every crystalliser to another point of its batch.
def rv(key, default):
    return {'tag': f'internal/{key}', 'or': default}


def rx(e, default):
    return {'expr': e, 'or': default}


HEAT = rv('rcp_heat_temp', 70)
COOL1 = rv('rcp_cool1_end', 38)
FINAL = rv('rcp_final_temp', 20.5)
AGIT = rv('rcp_agit_rpm', 22)
SQUEEZE = rv('rcp_squeeze_bar', 15.0)


def final_plus(dx):
    return rx(f'{{internal/rcp_final_temp}} + {dx}', round(20.5 + dx, 2))


# Crystallisers ---------------------------------------------------------------
CR_SEQ = {}
for i, n in enumerate(CRS):
    u = f'cr{n}'
    p = f'frac/crystallisers/{u}'
    ph = -i * CR_STAGGER
    d = [s for _, s in CR_STEPS]
    seed = n
    CR_SEQ[n] = dict(
        step=tag(f'{u}_step', f'CR-{n} step', '', 0, 6, path=f'{p}/step', decimals=0,
                 sim_spec=seq(steps_of(CR_STEPS, [1, 2, 3, 4, 5, 6]), ph),
                 cfg={'batch': {
                     'unit': f'CR-{n}', 'kind': 'crystalliser',
                     'steps': ['Idle'] + [s for s, _ in CR_STEPS],
                     'start_step': 1,
                     'number': ref(f'{u}_batch'),
                     'values': [
                         {'name': 'Feed', 'tag': ref(f'{u}_feed_t'), 'agg': 'max', 'unit': 't', 'daily': 'sum'},
                         {'name': 'Olein', 'tag': ref(f'{u}_olein_t'), 'agg': 'max', 'unit': 't', 'daily': 'sum'},
                         {'name': 'Stearin', 'tag': ref(f'{u}_stearin_t'), 'agg': 'max', 'unit': 't', 'daily': 'sum'},
                         {'name': 'Olein yield', 'tag': ref(f'{u}_yield'), 'agg': 'last', 'unit': '%', 'daily': 'avg'},
                         {'name': 'Final temperature', 'tag': ref(f'{u}_tic_pv'), 'agg': 'min', 'unit': '°C', 'daily': 'avg'},
                         {'name': 'Energy', 'tag': ref(f'{u}_energy_kwh'), 'agg': 'max', 'unit': 'kWh', 'daily': 'sum'},
                     ]}}),
        step_min=tag(f'{u}_step_min', f'CR-{n} time in step', 'min', 0, 60, path=f'{p}/step_time', decimals=1,
                     sim_spec=seq([[s, 0, s / 60] for s in d], ph), history=0.5),
        batch=tag(f'{u}_batch', f'CR-{n} batch number', '', 0, 999999, path=f'{p}/batch', decimals=0,
                  sim_spec={'wave': 'count', 'period': CR_T, 'epoch': EPOCH, 'phase': ph, 'start': 1}),
        pv=tag(f'{u}_tic_pv', f'TIC-{n} oil temperature', '°C', 0, 90, path=f'{p}/tic/pv', history=0.2,
               sim_spec=seq([[d[0], 62, 64.5], [d[1], 64.5, HEAT], [d[2], HEAT, COOL1, 'exp'],
                             [d[3], COOL1, final_plus(0.5), 'exp'], [d[4], final_plus(0.5), final_plus(0.1)],
                             [d[5], final_plus(0.1), final_plus(0.7)]], ph, noise=0.08),
               alarm={'warn': 75.0, 'crit': 82.0, 'low_warn': 8.0, 'deadband': 0.5, 'on_delay_secs': 5,
                      'action': 'Check the hot-water valve and the TIC in manual; stop heating if the temperature still rises.'}),
        sp=tag(f'{u}_tic_sp', f'TIC-{n} setpoint (program)', '°C', 0, 90, path=f'{p}/tic/sp', history=0.2,
               sim_spec=seq([[d[0], 65, 65], [d[1], HEAT, HEAT], [d[2], HEAT, COOL1], [d[3], COOL1, FINAL],
                             [d[4], FINAL, FINAL], [d[5], FINAL, FINAL]], ph)),
        cv=tag(f'{u}_tic_cv', f'TIC-{n} water valve output', '%', 0, 100, path=f'{p}/tic/cv', decimals=0, history=1.0,
               sim_spec=seq([[d[0], 0, 0], [d[1], 65, 40], [d[2], 90, 45], [d[3], 95, 55], [d[4], 35, 30],
                             [d[5], 20, 20]], ph, noise=1.5, min=0, max=100)),
        water=tag(f'{u}_water_tt', f'CR-{n} coil water inlet temperature', '°C', 0, 100, path=f'{p}/water_in', history=0.2,
                  sim_spec=seq([[d[0], 70, 72], [d[1], 75, 75], [d[2], 31, 30], [d[3], 12, 11], [d[4], 15, 15],
                                [d[5], 16, 16]], ph, noise=0.1)),
        lt=tag(f'{u}_lt', f'CR-{n} level', '%', 0, 100, path=f'{p}/level', decimals=0, history=0.5,
               sim_spec=seq([[d[0], 3, 92], [d[1], 92, 92], [d[2], 92, 92], [d[3], 92, 92], [d[4], 92, 92],
                             [d[5], 92, 3]], ph, noise=0.2, min=0, max=100),
               alarm={'warn': 96.0, 'crit': 98.0, 'deadband': 1.0,
                      'action': 'Stop the feed pump P-101; check the level transmitter and the fill valve.'}),
        rpm=tag(f'{u}_agit_rpm', f'CR-{n} agitator speed', 'rpm', 0, 60, path=f'{p}/agitator/speed', decimals=0,
                history=0.5,
                sim_spec=seq([[d[0], 10, 35], [d[1], 35, 35], [d[2], 35, 28], [d[3], 28, AGIT],
                              [d[4], rx('{internal/rcp_agit_rpm} - 4', 18), rx('{internal/rcp_agit_rpm} - 4', 18)],
                              [d[5], 12, 12]], ph, noise=0.2)),
        amps=tag(f'{u}_agit_a', f'CR-{n} agitator current', 'A', 0, 40, path=f'{p}/agitator/current', history=0.3,
                 sim_spec=seq([[d[0], 6, 14], [d[1], 14, 14], [d[2], 14, 17], [d[3], 17, 21], [d[4], 19, 19],
                               [d[5], 15, 8]], ph, noise=0.3),
                 alarm={'warn': 30.0, 'crit': 35.0, 'deadband': 1.0,
                        'action': 'High agitator load: the crystal slurry is too thick. Check the cooling rate and the final temperature.'}),
        run=tag(f'{u}_agit_run', f'CR-{n} agitator running', '', 0, 1, path=f'{p}/agitator/run', bool_=True,
                sim_spec={'wave': 'constant', 'value': 1}),
        trip=tag(f'{u}_agit_trip', f'CR-{n} agitator trip', '', 0, 1, path=f'{p}/agitator/trip', bool_=True,
                 # CR-104's agitator trips for a few minutes every three hours (alarm demo).
                 sim_spec=({'wave': 'square_wave', 'period_sec': 10800, 'duty_pct': 2, 'high_value': 1,
                            'low_value': 0, 'phase': -5400} if n == 104 else {'wave': 'constant', 'value': 0}),
                 alarm={'crit': 1.0, 'action': 'Agitator stopped: the batch will set solid. Reset the motor protection and restart within 10 minutes, or heat the batch back up.'}),
        feed_t=tag(f'{u}_feed_t', f'CR-{n} batch feed', 't', 0, 40, path=f'{p}/batch/feed', decimals=1,
                   sim_spec=seq([[d[0], 0, BATCH_T], [CR_T - d[0], BATCH_T, BATCH_T]], ph, vary=0.013, scale=True, seed=seed, min=0)),
        olein_t=tag(f'{u}_olein_t', f'CR-{n} batch olein', 't', 0, 40, path=f'{p}/batch/olein', decimals=1,
                    sim_spec=seq([[CR_T - d[5], 0, 0], [d[5], 0, BATCH_T * 0.76]], ph, vary=0.6 / (BATCH_T * 0.76), scale=True, seed=seed, min=0)),
        stearin_t=tag(f'{u}_stearin_t', f'CR-{n} batch stearin', 't', 0, 40, path=f'{p}/batch/stearin', decimals=1,
                      sim_spec=seq([[CR_T - d[5], 0, 0], [d[5], 0, BATCH_T * 0.24]], ph, vary=-0.6 / (BATCH_T * 0.24), scale=True, seed=seed, min=0)),
        yld=tag(f'{u}_yield', f'CR-{n} olein yield (last batch)', '%', 0, 100, path=f'{p}/batch/yield', decimals=1,
                sim_spec=seq([[CR_T, 76.0, 76.0]], ph, vary=2.0, seed=seed),
                alarm={'low_warn': 72.0, 'deadband': 0.5,
                       'action': 'Low olein yield: check the final temperature and the squeeze pressure of the last cycle.'}),
        energy=tag(f'{u}_energy_kwh', f'CR-{n} batch energy (chilled water + agitator)', 'kWh', 0, 400,
                   path=f'{p}/batch/energy', decimals=0, history=1.0,
                   sim_spec=seq([[d[0], 0, 5], [d[1], 5, 12], [d[2], 12, 62], [d[3], 62, 190], [d[4], 190, 204],
                                 [d[5], 204, 212]], ph, vary=6, seed=seed, min=0)),
        mode=internal(f'{u}_mode', f'CR-{n} mode (0 auto, 1 manual)', '', 0, 1, path=f'{p}/mode', decimals=0),
        hold=internal(f'{u}_hold_cmd', f'CR-{n} hold request', '', 0, 1, path=f'{p}/hold', decimals=0),
    )

# Filter presses: press k takes the slurry of crystallisers k+1 and k+4 -------
FP = {}
for k, x in enumerate(PRESSES):
    u = f'fp201{x}'
    name = f'FP-201{x.upper()}'
    p = f'frac/filter_presses/{u}'
    start = (k * CR_STAGGER + sum(s for _, s in CR_STEPS[:5])) % FP_T   # the crystalliser's filtration start
    ph = -start
    d = [s for _, s in FP_STEPS]
    sq_peak = SQUEEZE
    FP[x] = dict(
        name=name,
        step=tag(f'{u}_step', f'{name} step', '', 0, 5, path=f'{p}/step', decimals=0,
                 sim_spec=seq(steps_of(FP_STEPS, [1, 2, 3, 4, 5]), ph),
                 cfg={'batch': {
                     'unit': name, 'kind': 'filter_press',
                     'steps': ['Idle'] + [s for s, _ in FP_STEPS],
                     'start_step': 1,
                     'number': ref(f'{u}_cycle'),
                     'values': [
                         {'name': 'Max feed pressure', 'tag': ref(f'{u}_feed_pt'), 'agg': 'max', 'unit': 'bar', 'daily': 'max'},
                         {'name': 'Max squeeze pressure', 'tag': ref(f'{u}_sq_pt'), 'agg': 'max', 'unit': 'bar', 'daily': 'max'},
                         {'name': 'Filtrate', 'tag': ref(f'{u}_filtrate_m3'), 'agg': 'max', 'unit': 'm³', 'daily': 'sum'},
                     ]}}),
        step_min=tag(f'{u}_step_min', f'{name} time in step', 'min', 0, 30, path=f'{p}/step_time', decimals=1,
                     sim_spec=seq([[s, 0, s / 60] for s in d], ph), history=0.5),
        cycle=tag(f'{u}_cycle', f'{name} cycle number', '', 0, 999999, path=f'{p}/cycle', decimals=0,
                  sim_spec={'wave': 'count', 'period': FP_T, 'epoch': EPOCH, 'phase': ph, 'start': 1}),
        feed=tag(f'{u}_feed_pt', f'{name} feed pressure', 'bar', 0, 8, path=f'{p}/feed_pressure', history=0.05,
                 sim_spec=seq([[d[0], 0.3, 3.6, 'exp'], [d[1], 0.4, 0.2], [d[2], 0, 0], [d[3], 0, 0], [d[4], 0, 0]],
                              ph, noise=0.03, min=0),
                 alarm={'warn': 4.5, 'crit': 6.0, 'deadband': 0.2, 'on_delay_secs': 5,
                        'action': 'High feed pressure: cloths are blinding. Finish the cycle and plan a cloth wash.'}),
        sq=tag(f'{u}_sq_pt', f'{name} squeeze pressure', 'bar', 0, 30, path=f'{p}/squeeze_pressure', history=0.1,
               sim_spec=seq([[d[0], 0, 0], [d[1], 0.5, sq_peak, 'exp'], [d[2], 1.0, 0.2], [d[3], 0, 0], [d[4], 0, 0]],
                            ph, noise=0.05, min=0, **({'vary': 1.4, 'seed': 31} if x == 'c' else {})),
               alarm={'warn': 16.0, 'crit': 18.0, 'deadband': 0.3,
                      'action': 'Squeeze pressure above the membrane rating: stop the squeeze pump and check the pressure control valve.'}),
        flow=tag(f'{u}_filtrate_flow', f'{name} olein filtrate flow', 'm³/h', 0, 80, path=f'{p}/filtrate_flow', history=0.5,
                 sim_spec=seq([[d[0], 42, 16, 'exp'], [d[1], 14, 1.5, 'exp'], [d[2], 2.5, 0], [d[3], 0, 0], [d[4], 0, 0]],
                              ph, noise=0.4, min=0)),
        filtrate=tag(f'{u}_filtrate_m3', f'{name} filtrate this cycle', 'm³', 0, 40, path=f'{p}/filtrate', history=0.1,
                     sim_spec=seq([[d[0], 0, 21.5], [d[1], 21.5, 24.8], [d[2], 24.8, 25.1], [d[3], 25.1, 25.1],
                                   [d[4], 25.1, 25.1]], ph, min=0)),
        air=tag(f'{u}_blow_pt', f'{name} blow air pressure', 'bar', 0, 10, path=f'{p}/blow_pressure', history=0.1,
                sim_spec=seq([[d[0], 0, 0], [d[1], 0, 0], [d[2], 5.8, 5.2], [d[3], 0, 0], [d[4], 0, 0]], ph, noise=0.05, min=0)),
        plates=tag(f'{u}_plates_open', f'{name} plate pack open', '', 0, 1, path=f'{p}/plates_open', bool_=True,
                   sim_spec=seq(steps_of(FP_STEPS, [0, 0, 0, 1, 0]), ph)),
        hyd=tag(f'{u}_hyd_pt', f'{name} closing hydraulic pressure', 'bar', 0, 400, path=f'{p}/hydraulic_pressure',
                decimals=0, history=2.0,
                sim_spec=seq([[d[0], 285, 285], [d[1], 290, 290], [d[2], 285, 285], [d[3], 0, 0], [d[4], 0, 280]], ph,
                             noise=1.0, min=0)),
        mode=internal(f'{u}_mode', f'{name} mode (0 auto, 1 manual)', '', 0, 1, path=f'{p}/mode', decimals=0),
        hold=internal(f'{u}_hold_cmd', f'{name} hold request', '', 0, 1, path=f'{p}/hold', decimals=0),
    )

# Tanks -------------------------------------------------------------------------
TK = dict(
    feed_lt=tag('tk101_lt', 'TK-101 feed/melt tank level', '%', 0, 100, path='frac/tanks/tk101/level', history=0.2,
                sim_spec=seq([[180, 72, 61], [180, 61, 72]], 0, noise=0.1),
                alarm={'warn': 90.0, 'crit': 95.0, 'low_warn': 25.0, 'low_crit': 15.0, 'deadband': 1.0,
                       'action': 'Low feed: crystallisers cannot fill. Start a transfer from the RBD storage tank.'}),
    feed_tt=tag('tk101_tt', 'TK-101 oil temperature', '°C', 0, 100, path='frac/tanks/tk101/temperature', history=0.2,
                sim_spec={'wave': 'sinusoidal', 'center': 66, 'amplitude': 0.8, 'period_sec': 1800, 'noise_pct': 0.1},
                alarm={'low_warn': 60.0, 'warn': 75.0, 'deadband': 0.5,
                       'action': 'Feed must be fully melted (above 60 °C): check the heating coil and hot-water supply.'}),
    feed_pump=tag('p101_run', 'P-101 feed pump running', '', 0, 1, path='frac/tanks/p101/run', bool_=True,
                  sim_spec=seq([[180, 1, 1], [180, 0, 0]], 0)),
    olein_lt=tag('tk301_lt', 'TK-301 olein tank level', '%', 0, 100, path='frac/tanks/tk301/level', history=0.2,
                 sim_spec=seq([[12600, 18, 84], [1800, 84, 18]], 0, noise=0.1),
                 alarm={'warn': 88.0, 'crit': 94.0, 'deadband': 1.0,
                        'action': 'Olein tank nearly full: start P-301 to storage or hold the next filtration.'}),
    olein_tt=tag('tk301_tt', 'TK-301 olein temperature', '°C', 0, 60, path='frac/tanks/tk301/temperature', history=0.2,
                 sim_spec={'wave': 'sinusoidal', 'center': 24.5, 'amplitude': 0.6, 'period_sec': 2400}),
    olein_pump=tag('p301_run', 'P-301 olein transfer pump running', '', 0, 1, path='frac/tanks/p301/run', bool_=True,
                   sim_spec=seq([[12600, 0, 0], [1800, 1, 1]], 0)),
    stearin_lt=tag('tk302_lt', 'TK-302 stearin tank level', '%', 0, 100, path='frac/tanks/tk302/level', history=0.2,
                   sim_spec=seq([[9000, 15, 80], [1800, 80, 15]], 0, noise=0.1),
                   alarm={'warn': 88.0, 'crit': 94.0, 'deadband': 1.0,
                          'action': 'Stearin tank nearly full: start P-302 to storage.'}),
    stearin_tt=tag('tk302_tt', 'TK-302 stearin temperature (melted)', '°C', 0, 100, path='frac/tanks/tk302/temperature',
                   history=0.2, sim_spec={'wave': 'sinusoidal', 'center': 64, 'amplitude': 1.2, 'period_sec': 3000},
                   alarm={'low_warn': 55.0, 'deadband': 0.5,
                          'action': 'Stearin is setting: check the tank heating coil.'}),
    stearin_pump=tag('p302_run', 'P-302 stearin transfer pump running', '', 0, 1, path='frac/tanks/p302/run', bool_=True,
                     sim_spec=seq([[9000, 0, 0], [1800, 1, 1]], 0)),
)

# Utilities -------------------------------------------------------------------
UT = dict(
    cws=tag('ct501_supply_tt', 'CT-501 cooling water supply temperature', '°C', 0, 50, path='frac/utilities/ct501/supply',
            history=0.2, sim_spec={'wave': 'sinusoidal', 'center': 30.5, 'amplitude': 1.2, 'period_sec': 3600},
            alarm={'warn': 33.0, 'crit': 35.0, 'deadband': 0.3,
                   'action': 'Cooling water too warm: check the cooling tower fans and the make-up water.'}),
    cwr=tag('ct501_return_tt', 'CT-501 cooling water return temperature', '°C', 0, 60, path='frac/utilities/ct501/return',
            history=0.2, sim_spec={'wave': 'sinusoidal', 'center': 36.0, 'amplitude': 1.6, 'period_sec': 3600}),
    cw_pump=tag('p501_run', 'P-501 cooling water pump running', '', 0, 1, path='frac/utilities/p501/run', bool_=True,
                sim_spec={'wave': 'constant', 'value': 1}),
    cw_trip=tag('p501_trip', 'P-501 cooling water pump trip', '', 0, 1, path='frac/utilities/p501/trip', bool_=True,
                sim_spec={'wave': 'constant', 'value': 0},
                alarm={'crit': 1.0, 'action': 'Cooling water lost: crystallisers in Cool 1 stop cooling. Start the standby pump.'}),
    chws=tag('ch502_supply_tt', 'CH-502 chilled water supply temperature', '°C', 0, 30, path='frac/utilities/ch502/supply',
             history=0.1, sim_spec={'wave': 'sinusoidal', 'center': 10.8, 'amplitude': 2.4, 'period_sec': 2700},
             alarm={'warn': 13.0, 'crit': 16.0, 'deadband': 0.3, 'on_delay_secs': 10,
                    'action': 'Chilled water too warm: Cool 2 will take longer. Check the chiller load and the second compressor.'}),
    chwr=tag('ch502_return_tt', 'CH-502 chilled water return temperature', '°C', 0, 30, path='frac/utilities/ch502/return',
             history=0.1, sim_spec={'wave': 'sinusoidal', 'center': 15.6, 'amplitude': 2.6, 'period_sec': 2700}),
    ch_kw=tag('ch502_kw', 'CH-502 chiller power', 'kW', 0, 400, path='frac/utilities/ch502/power', decimals=0, history=2.0,
              sim_spec={'wave': 'sinusoidal', 'center': 185, 'amplitude': 35, 'period_sec': 2700, 'noise_pct': 1}),
    ch_run=tag('ch502_run', 'CH-502 chiller running', '', 0, 1, path='frac/utilities/ch502/run', bool_=True,
               sim_spec={'wave': 'constant', 'value': 1}),
    hw=tag('hw503_tt', 'HW-503 hot water supply temperature', '°C', 0, 100, path='frac/utilities/hw503/supply', history=0.2,
           sim_spec={'wave': 'sinusoidal', 'center': 78, 'amplitude': 1.0, 'period_sec': 1500},
           alarm={'low_warn': 72.0, 'deadband': 0.5, 'action': 'Hot water too cold: feed melting and Heat steps slow down. Check the boiler.'}),
    air=tag('ac504_pt', 'AC-504 compressed air header pressure', 'bar', 0, 10, path='frac/utilities/ac504/pressure',
            history=0.05, sim_spec={'wave': 'sinusoidal', 'center': 6.6, 'amplitude': 0.25, 'period_sec': 600, 'noise_pct': 0.5},
            alarm={'low_warn': 5.8, 'low_crit': 5.0, 'deadband': 0.1,
                   'action': 'Low air: the core blow and the valves are at risk. Check the compressor and the dryer.'}),
    plant_kw=tag('em505_kw', 'EM-505 plant power', 'kW', 0, 1000, path='frac/utilities/em505/power', decimals=0, history=3.0,
                 sim_spec={'wave': 'sinusoidal', 'center': 395, 'amplitude': 45, 'period_sec': 2160, 'noise_pct': 1}),
    plant_kwh=tag('em505_kwh', 'EM-505 plant energy', 'kWh', 0, 1e9, path='frac/utilities/em505/energy', decimals=0,
                  history=1.0, sim_spec={'wave': 'counter', 'rate_per_hour': 395, 'epoch': EPOCH, 'start': 125000},
                  cfg={'report': {'daily': 'delta', 'label': 'Plant electricity'}}),
    chw_kwh=tag('ch502_kwh_th', 'CH-502 chilled water energy (thermal)', 'kWh', 0, 1e9, path='frac/utilities/ch502/energy',
                decimals=0, history=1.0, sim_spec={'wave': 'counter', 'rate_per_hour': 560, 'epoch': EPOCH, 'start': 210000},
                cfg={'report': {'daily': 'delta', 'label': 'Chilled water (thermal)'}}),
)

# KPIs (what a PLC or a script would compute; simulated here) -------------------
KPI = dict(
    yield_avg=tag('kpi_olein_yield', 'Olein yield, last 6 batches', '%', 0, 100, path='frac/kpi/olein_yield',
                  sim_spec=seq([[CR_STAGGER, 76.1, 76.1]], 0, vary=0.6, seed=3)),
    olein_rate=tag('kpi_olein_tph', 'Olein production rate', 't/h', 0, 60, path='frac/kpi/olein_rate',
                   sim_spec={'wave': 'sinusoidal', 'center': 38.0, 'amplitude': 1.5, 'period_sec': 3600}),
    sec=tag('kpi_kwh_per_t', 'Specific electricity', 'kWh/t', 0, 50, path='frac/kpi/specific_energy',
            sim_spec={'wave': 'sinusoidal', 'center': 7.9, 'amplitude': 0.6, 'period_sec': 2160}),
    cr_cycle=tag('kpi_cr_cycle_min', 'Crystalliser cycle, average', 'min', 0, 120, path='frac/kpi/cr_cycle', decimals=0,
                 sim_spec={'wave': 'constant', 'value': CR_T / 60}),
    fp_cycle=tag('kpi_fp_cycle_min', 'Filter press cycle, average', 'min', 0, 60, path='frac/kpi/fp_cycle', decimals=0,
                 sim_spec={'wave': 'constant', 'value': FP_T / 60}),
)

# Recipe parameters (internal tags; Recipes loads them, a PLC would read them) --
RCP = dict(
    heat=internal('rcp_heat_temp', 'Recipe: heat (erase crystal memory) to', '°C', 50, 80, path='frac/recipe/heat_temp'),
    cool1=internal('rcp_cool1_end', 'Recipe: Cool 1 end temperature', '°C', 20, 50, path='frac/recipe/cool1_end'),
    final=internal('rcp_final_temp', 'Recipe: final crystallisation temperature', '°C', 5, 30, path='frac/recipe/final_temp'),
    cool1_min=internal('rcp_cool1_min', 'Recipe: Cool 1 time', 'min', 10, 300, path='frac/recipe/cool1_time', decimals=0),
    cool2_min=internal('rcp_cool2_min', 'Recipe: Cool 2 time', 'min', 10, 600, path='frac/recipe/cool2_time', decimals=0),
    hold_min=internal('rcp_hold_min', 'Recipe: hold time', 'min', 0, 600, path='frac/recipe/hold_time', decimals=0),
    agit=internal('rcp_agit_rpm', 'Recipe: agitator speed in crystallisation', 'rpm', 5, 60, path='frac/recipe/agit_rpm', decimals=0),
    sq_bar=internal('rcp_squeeze_bar', 'Recipe: squeeze pressure', 'bar', 2, 30, path='frac/recipe/squeeze_bar'),
    sq_min=internal('rcp_squeeze_min', 'Recipe: squeeze time', 'min', 1, 60, path='frac/recipe/squeeze_time', decimals=0),
    blow_min=internal('rcp_blow_min', 'Recipe: core blow time', 'min', 0, 20, path='frac/recipe/blow_time', decimals=0),
    number=internal('rcp_number', 'Recipe in use', '', 0, 99, path='frac/recipe/number', decimals=0),
)

RECIPES = [
    ('Olein IV 56, single stage', 1, 'Standard palm olein from RBD palm oil.',
     dict(rcp_heat_temp=70, rcp_cool1_end=38, rcp_final_temp=20.5, rcp_cool1_min=150, rcp_cool2_min=240, rcp_hold_min=120,
          rcp_agit_rpm=22, rcp_squeeze_bar=15, rcp_squeeze_min=12, rcp_blow_min=4)),
    ('Olein IV 58, single stage', 2, 'Lower final temperature and a longer hold for a softer olein.',
     dict(rcp_heat_temp=70, rcp_cool1_end=36, rcp_final_temp=18, rcp_cool1_min=150, rcp_cool2_min=300, rcp_hold_min=180,
          rcp_agit_rpm=20, rcp_squeeze_bar=15.5, rcp_squeeze_min=14, rcp_blow_min=4)),
    ('Super olein IV 64, second stage', 3, 'Second fractionation of IV 56 olein; slow cooling, long hold.',
     dict(rcp_heat_temp=50, rcp_cool1_end=25, rcp_final_temp=12, rcp_cool1_min=120, rcp_cool2_min=420, rcp_hold_min=360,
          rcp_agit_rpm=16, rcp_squeeze_bar=12, rcp_squeeze_min=15, rcp_blow_min=3)),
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
        self.refs.extend(re.findall(r'(?:frac|internal)/[a-z0-9_]+', json.dumps(cfg)))
        self.rows.append(row)
        return row

    # building blocks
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

    def line(self, pid, x, y, pts, color=PIPE, sw=6, **kw):
        """A pipe or line through absolute points (x, y offset them)."""
        xs = [p[0] + x for p in pts]
        ys = [p[1] + y for p in pts]
        bx = min(xs) - sw / 2
        by = min(ys) - sw / 2
        w = max(xs) - min(xs) + sw
        h = max(ys) - min(ys) + sw
        rel = [[round(px - bx, 1), round(py - by, 1)] for px, py in zip(xs, ys)]
        return self.add(pid, 'shape', bx, by, w, h, shape='polyline', points=rel, stroke=color, strokeWidth=sw,
                        fill='none', **kw)

    def button(self, pid, x, y, w, h, label, actions, active=False, size=14, **kw):
        g = f'g_{pid}'
        self.rect(f'{pid}_b', x, y, w, h, fill=DARK if active else '#ffffff', stroke=STROKE, sw=1, radius=5, group=g,
                  label=label, actions=actions, **kw)
        self.text(f'{pid}_t', x, y, w, h, label, size, align='center', fontWeight='bold',
                  color='#ffffff' if active else INK, group=g)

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


SCENE = 'frac_3d'
# Where each 2D screen sits in the 3D screen ('' = the whole plant).
AREA_3D = {'frac': '', 'crystallisers': 'crystallisers', 'filter_presses': 'presses', 'tank_farm': 'products',
           'utilities': 'utilities', 'alarms_trends': ''}

NAV = [('frac', 'Plant overview'), ('crystallisers', 'Crystallisers'), ('filter_presses', 'Filter presses'),
       ('tank_farm', 'Tank farm'), ('utilities', 'Utilities'), ('alarms_trends', 'Alarms & trends')]


def header(s, title):
    s.rect('hdr', 0, 0, 1920, 64, fill='#cfd3d8', stroke='none', sw=0, radius=0)
    s.text('hdr_plant', 24, 6, 520, 30, 'Dry fractionation · Line 1', 20, fontWeight='bold')
    s.text('hdr_title', 24, 34, 520, 24, title, 14, color=MUTED)
    if s.id in AREA_3D:
        s.button('nav_3d', 304, 9, 92, 24, '3D view ›', s3.button_3d(SCENE, AREA_3D[s.id]), size=12)
    x = 560
    for sid, label in NAV:
        s.button(f'nav_{sid}', x, 12, 168 if sid == 'alarms_trends' else 150, 40, label,
                 [{'do': 'open', 'screen': sid, 'as': 'replace'}], active=(sid == s.id), size=14)
        x += 178 if sid == 'alarms_trends' else 158
    s.button('nav_recipe', x + 8, 12, 120, 40, 'Recipe', [{'do': 'open', 'screen': 'recipe', 'as': 'popup'}])
    s.text('hdr_sim', 1780, 16, 120, 32, 'SIMULATION', 12, align='center', fontWeight='bold', color='#ffffff',
           background=MUTED)


def step_banner_expr(step_ref, names):
    cases = [{'op': '==', 'v': i, 'out': n.split(' (')[0].upper()} for i, n in enumerate(names) if i > 0]
    return mp(v(step_ref), cases, 'IDLE')


def vessel(s, pid, x, y, w, h, level_ref, fill=OIL, label=None, actions=None, cone=True, group=None):
    """A vertical vessel: body with a level fill, optional cone bottom."""
    body_h = h - (w * 0.35 if cone else 0)
    s.add(f'{pid}_body', 'shape', x, y, w, body_h, shape='round_rect', radius=min(24, w / 4), fill=fill,
          fillBackground=BODY, fillPercent=0, stroke=STROKE, strokeWidth=2,
          bindings={'fillPercent': expr(f'clamp({v(level_ref)}, 0, 100)')}, label=label, actions=actions, group=group)
    if cone:
        ch = w * 0.35
        s.add(f'{pid}_cone', 'shape', x, y + body_h - 1, w, ch, shape='polygon',
              points=[[0, 0], [w, 0], [w * 0.62, ch], [w * 0.38, ch]], fill=BODY, stroke=STROKE, strokeWidth=2,
              label=label, actions=actions, group=group)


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


def pump(s, pid, x, y, run_ref, label):
    s.add(f'{pid}_c', 'shape', x, y, 44, 44, shape='ellipse', stroke=STROKE, strokeWidth=2, fill='#ffffff',
          bindings={'fill': mp(v(run_ref), [{'op': '>=', 'v': 1, 'out': DARK}], '#ffffff')})
    s.add(f'{pid}_a', 'shape', x + 12, y + 10, 24, 24, shape='polygon', points=[[0, 0], [24, 12], [0, 24]],
          stroke=STROKE, strokeWidth=1.5,
          fill='#ffffff', bindings={'fill': mp(v(run_ref), [{'op': '>=', 'v': 1, 'out': '#ffffff'}], '#d5d9de')})
    s.text(f'{pid}_n', x - 20, y + 46, 84, 20, label, 12, align='center', fontWeight='bold')


def tic_box(s, pid, x, y, n, pv, sp, cv, actions=None):
    """ISA-style controller box: TIC-nnn, PV, SV, CV."""
    s.rect(f'{pid}_box', x, y, 170, 96, fill='#ffffff', stroke=STROKE, sw=1, radius=3, actions=actions,
           label=f'TIC-{n}')
    s.text(f'{pid}_tag', x + 8, y + 4, 154, 20, f'TIC-{n}', 13, fontWeight='bold')
    for i, (lab, r, fmt) in enumerate([('PV', pv, '%.1f °C'), ('SV', sp, '%.1f °C'), ('CV', cv, '%.0f %%')]):
        s.text(f'{pid}_{lab}_l', x + 8, y + 26 + i * 22, 30, 20, lab, 12, color=MUTED)
        s.value(f'{pid}_{lab}', x + 40, y + 26 + i * 22, 122, 20, r, fmt, 14, align='right',
                **({'bindings': {'color': mp(v(pv), [{'op': '>=', 'v': 75, 'out': ALARM}], INK)}} if lab == 'PV' else {}))


def press_drawing(s, pid, x, y, w, h, f, actions=None):
    """A membrane filter press: head, plate pack, tail and beam; plates spread when open."""
    s.rect(f'{pid}_beam', x, y + 8, w, 10, fill='#c4c9cf', stroke=STROKE, sw=1, radius=2)
    s.rect(f'{pid}_head', x, y + 18, 26, h - 18, fill='#d5d9de', stroke=STROKE, sw=2, radius=2, actions=actions,
           label=f['name'])
    s.rect(f'{pid}_tail', x + w - 26, y + 18, 26, h - 18, fill='#d5d9de', stroke=STROKE, sw=2, radius=2,
           actions=actions, label=f['name'])
    plates = 16
    span = w - 60
    for i in range(plates):
        px = x + 30 + i * (span * 0.62 / plates)
        s.add(f'{pid}_pl{i}', 'shape', px, y + 24, 9, h - 30, shape='rect', fill=BODY, stroke=STROKE, strokeWidth=1,
              bindings={'offsetX': expr(f'{v(f["plates"])} * {round(i * span * 0.36 / plates, 1)}'),
                        'fill': mp(v(f['step']), [{'op': '==', 'v': 2, 'out': '#b9c3cf'}, {'op': '==', 'v': 1, 'out': OIL}],
                                   BODY)},
              actions=actions, label=f['name'])


def cr_steps_bar(s, pid, x, y, w, step_ref, names, h=26, size=11):
    n = len(names) - 1
    bw = w / n
    for i in range(1, n + 1):
        s.add(f'{pid}_s{i}', 'shape', x + (i - 1) * bw, y, bw - 3, h, shape='rect', stroke=STROKE, strokeWidth=1,
              fill='#ffffff', bindings={'fill': mp(v(step_ref), [{'op': '==', 'v': i, 'out': DARK}], '#ffffff')})
        short = names[i].split(' (')[0]
        s.text(f'{pid}_s{i}_t', x + (i - 1) * bw, y, bw - 3, h, short, size, align='center',
               bindings={'color': mp(v(step_ref), [{'op': '==', 'v': i, 'out': '#ffffff'}], INK)})


CR_NAMES = ['Idle'] + [n for n, _ in CR_STEPS]
FP_NAMES = ['Idle'] + [n for n, _ in FP_STEPS]

screens = []

# Overview ---------------------------------------------------------------------
ov = Screen('frac', 'Plant overview', sim=True)
header(ov, 'Plant overview')
ov.text('ov_flow', 40, 80, 1000, 26, 'Feed  ›  crystallisation  ›  membrane filtration  ›  olein and stearin', 15,
        color=MUTED)
# Feed tank
ov.line('feed_out', 0, 0, [[190, 420], [236, 420]], sw=6)
ov.line('feed_hdr', 0, 0, [[276, 420], [300, 420], [300, 140], [1430, 140]], sw=6)
ov.line('feed_hdr_flow', 0, 0, [[276, 420], [300, 420], [300, 140], [1430, 140]], color=OIL, sw=3, dash='dash',
        bindings={'visible': expr(f'{v(TK["feed_pump"])} >= 1')})
vessel(ov, 'tk101', 40, 170, 150, 330, TK['feed_lt'], label='TK-101',
       actions=[{'do': 'open', 'screen': 'tank_farm', 'as': 'replace'}])
ov.text('tk101_n', 30, 510, 170, 24, 'TK-101 feed', 15, align='center', fontWeight='bold')
ov.value('tk101_l', 30, 534, 170, 22, TK['feed_lt'], '%.0f %%', 15, align='center')
ov.value('tk101_t', 30, 556, 170, 22, TK['feed_tt'], '%.1f °C', 15, align='center')
pump(ov, 'p101', 234, 398, TK['feed_pump'], 'P-101')
# Crystallisers
for i, n in enumerate(CRS):
    c = CR_SEQ[n]
    x = 330 + i * 185
    pop = [{'do': 'open', 'screen': f'cr{n}_faceplate', 'as': 'popup'}]
    ov.line(f'cr{n}_in', 0, 0, [[x + 65, 140], [x + 65, 196]], sw=4)
    vessel(ov, f'cr{n}', x, 196, 130, 290, c['lt'], label=f'CR-{n}', actions=pop)
    motor(ov, f'cr{n}_m', x + 47, 158, 36, c['run'], c['trip'], actions=pop, label=f'CR-{n} agitator')
    ov.text(f'cr{n}_n', x - 10, 504, 150, 24, f'CR-{n}', 16, align='center', fontWeight='bold')
    ov.text(f'cr{n}_st', x - 10, 528, 150, 24, 'IDLE', 12, align='center', fontWeight='bold', color='#ffffff',
            background=MUTED, bindings={'text': step_banner_expr(c['step'], CR_NAMES),
                                        'background': mp(v(c['trip']), [{'op': '>=', 'v': 1, 'out': ALARM}], MUTED)})
    ov.value(f'cr{n}_t', x - 10, 554, 150, 22, c['pv'], '%.1f °C', 15, align='center')
    ov.value(f'cr{n}_tm', x - 10, 576, 150, 20, c['step_min'], '%.1f min in step', 12, align='center', color=MUTED)
    ov.value(f'cr{n}_b', x - 10, 596, 150, 20, c['batch'], 'batch %04.0f', 12, align='center', color=MUTED)
    ov.line(f'cr{n}_out', 0, 0, [[x + 65, 484], [x + 65, 496]], sw=4)
    ov.line(f'cr{n}_out_flow', 0, 0, [[x + 65, 484], [x + 65, 496], [1430, 496]], color=OIL, sw=3, dash='dash',
            bindings={'visible': expr(f'{v(c["step"])} == 6')})
ov.line('slurry_hdr', 0, 0, [[395, 496], [1430, 496]], sw=4)
ov.text('to_presses', 1290, 474, 130, 20, 'slurry ›', 12, color=MUTED, align='right')
# Filter presses
for k, x_ in enumerate(PRESSES):
    f = FP[x_]
    y = 130 + k * 160
    pop = [{'do': 'open', 'screen': f'fp201{x_}_faceplate', 'as': 'popup'}]
    ov.line(f'fp{x_}_feed', 0, 0, [[1430, 496], [1430, y + 70], [1460, y + 70]], sw=4)
    press_drawing(ov, f'fp{x_}', 1460, y, 260, 110, f, actions=pop)
    ov.text(f'fp{x_}_n', 1730, y + 4, 170, 22, f['name'], 16, fontWeight='bold')
    ov.text(f'fp{x_}_st', 1730, y + 28, 170, 22, 'IDLE', 12, fontWeight='bold', color='#ffffff', background=MUTED,
            align='center', bindings={'text': step_banner_expr(f['step'], FP_NAMES)})
    ov.value(f'fp{x_}_sq', 1730, y + 54, 170, 20, f['sq'], 'squeeze %.1f bar', 12, color=MUTED)
    ov.value(f'fp{x_}_fl', 1730, y + 74, 170, 20, f['flow'], 'filtrate %.1f m³/h', 12, color=MUTED)
    ov.value(f'fp{x_}_cy', 1730, y + 94, 170, 20, f['cycle'], 'cycle %05.0f', 12, color=MUTED)
# Product tanks
for pid, nm, lt, tt, fill, xx in [('tk301', 'TK-301 olein', TK['olein_lt'], TK['olein_tt'], OIL, 1480),
                                   ('tk302', 'TK-302 stearin', TK['stearin_lt'], TK['stearin_tt'], STEARIN, 1700)]:
    vessel(ov, pid, xx, 650, 130, 250, lt, fill=fill, label=nm,
           actions=[{'do': 'open', 'screen': 'tank_farm', 'as': 'replace'}])
    ov.text(f'{pid}_n', xx - 20, 905, 170, 22, nm, 15, align='center', fontWeight='bold')
    ov.value(f'{pid}_l', xx - 20, 927, 170, 20, lt, '%.0f %%', 14, align='center')
    ov.value(f'{pid}_t', xx - 20, 947, 170, 20, tt, '%.1f °C', 14, align='center')
ov.line('olein_hdr', 0, 0, [[1590, 560], [1590, 600], [1545, 600], [1545, 650]], sw=4)
ov.line('stearin_hdr', 0, 0, [[1680, 560], [1680, 620], [1765, 620], [1765, 650]], sw=4, color='#b8ad8e')
# KPI and utilities panels
ov.rect('kpi_panel', 40, 660, 660, 300)
ov.text('kpi_h', 60, 670, 400, 26, 'Key figures', 16, fontWeight='bold')
for i, (lab, r, fmt) in enumerate([
        ('Olein yield, last 6 batches', KPI['yield_avg'], '%.1f %%'),
        ('Olein production', KPI['olein_rate'], '%.1f t/h'),
        ('Specific electricity', KPI['sec'], '%.1f kWh/t'),
        ('Crystalliser cycle', KPI['cr_cycle'], '%.0f min'),
        ('Filter press cycle', KPI['fp_cycle'], '%.0f min'),
        ('Plant power', UT['plant_kw'], '%.0f kW')]):
    ov.text(f'kpi{i}_l', 60, 706 + i * 40, 380, 32, lab, 15, color=MUTED)
    ov.value(f'kpi{i}_v', 440, 706 + i * 40, 240, 32, r, fmt, 20, align='right', fontWeight='bold')
ov.rect('ut_panel', 720, 660, 660, 300)
ov.text('ut_h', 740, 670, 400, 26, 'Utilities', 16, fontWeight='bold')
for i, (lab, r, fmt, alarm_hi) in enumerate([
        ('Cooling water supply (CT-501)', UT['cws'], '%.1f °C', 33),
        ('Chilled water supply (CH-502)', UT['chws'], '%.1f °C', 13),
        ('Chiller power', UT['ch_kw'], '%.0f kW', None),
        ('Hot water supply (HW-503)', UT['hw'], '%.1f °C', None),
        ('Compressed air (AC-504)', UT['air'], '%.2f bar', None),
        ('Plant energy meter (EM-505)', UT['plant_kwh'], '%.0f kWh', None)]):
    ov.text(f'ut{i}_l', 740, 706 + i * 40, 400, 32, lab, 15, color=MUTED)
    b = {'color': mp(v(r), [{'op': '>=', 'v': alarm_hi, 'out': ALARM}], INK)} if alarm_hi else {}
    ov.value(f'ut{i}_v', 1140, 706 + i * 40, 220, 32, r, fmt, 20, align='right', fontWeight='bold', bindings=b)
ov.add('ut_open', 'shape', 720, 660, 660, 300, shape='rect', fill='none', stroke='none', strokeWidth=0,
       label='Open utilities', actions=[{'do': 'open', 'screen': 'utilities', 'as': 'replace'}])
screens.append(ov)

# Crystallisers (detail of all six) ----------------------------------------------
cs = Screen('crystallisers', 'Crystallisers')
header(cs, 'Crystallisers CR-101 to CR-106: temperature program, agitator, batch')
for i, n in enumerate(CRS):
    c = CR_SEQ[n]
    col, row = i % 3, i // 3
    x0, y0 = 30 + col * 630, 84 + row * 496
    pop = [{'do': 'open', 'screen': f'cr{n}_faceplate', 'as': 'popup'}]
    p = f'c{n}'
    cs.rect(f'{p}_card', x0, y0, 610, 480)
    cs.text(f'{p}_n', x0 + 16, y0 + 8, 200, 28, f'CR-{n}', 20, fontWeight='bold')
    cs.value(f'{p}_b', x0 + 140, y0 + 10, 160, 24, c['batch'], 'batch %04.0f', 14, color=MUTED)
    cs.text(f'{p}_st', x0 + 330, y0 + 10, 264, 26, 'IDLE', 13, align='center', fontWeight='bold', color='#ffffff',
            background=MUTED, bindings={'text': step_banner_expr(c['step'], CR_NAMES)})
    # vessel with coil and water valve
    vessel(cs, p, x0 + 30, y0 + 90, 150, 300, c['lt'], label=f'CR-{n}', actions=pop)
    motor(cs, f'{p}_m', x0 + 85, y0 + 46, 40, c['run'], c['trip'], actions=pop, label=f'CR-{n} agitator')
    cs.line(f'{p}_shaft', 0, 0, [[x0 + 105, y0 + 86], [x0 + 105, y0 + 330]], color=STROKE, sw=3)
    cs.add(f'{p}_blade', 'shape', x0 + 70, y0 + 322, 70, 12, shape='round_rect', radius=5, fill='#ffffff',
           stroke=STROKE, strokeWidth=2,
           bindings={'scaleX': expr(f'clamp({v(c["rpm"])} / 35, 0.2, 1)')})
    for j in range(6):
        cs.line(f'{p}_coil{j}', 0, 0, [[x0 + 40, y0 + 150 + j * 34], [x0 + 170, y0 + 150 + j * 34]], color=WATER, sw=2,
                dash='dash')
    cs.value(f'{p}_lv', x0 + 30, y0 + 446, 150, 22, c['lt'], 'level %.0f %%', 14, align='center')
    # TIC box and values
    tic_box(cs, f'{p}_tic', x0 + 220, y0 + 56, n, c['pv'], c['sp'], c['cv'], actions=pop)
    rows_ = [('Coil water in', c['water'], '%.1f °C'), ('Agitator', c['rpm'], '%.0f rpm'),
             ('Agitator current', c['amps'], '%.1f A'), ('Time in step', c['step_min'], '%.1f min'),
             ('Batch energy', c['energy'], '%.0f kWh'), ('Last olein yield', c['yld'], '%.1f %%')]
    for j, (lab, r, fmt) in enumerate(rows_):
        yy = y0 + 166 + j * 30
        cs.text(f'{p}_r{j}_l', x0 + 220, yy, 200, 26, lab, 14, color=MUTED)
        cs.value(f'{p}_r{j}_v', x0 + 410, yy, 180, 26, r, fmt, 16, align='right')
    cs.text(f'{p}_trip', x0 + 400, y0 + 60, 190, 30, 'AGITATOR TRIP', 13, align='center', fontWeight='bold',
            color='#ffffff', background=ALARM, blinkColor='#ffffff',
            bindings={'visible': bind(c['trip']), 'blink': bind(c['trip'])})
    cs.text(f'{p}_man', x0 + 400, y0 + 96, 190, 26, 'MANUAL', 12, align='center', fontWeight='bold', color=INK,
            background='#ffffff', bindings={'visible': expr(f'{v(c["mode"])} >= 1')})
    cr_steps_bar(cs, f'{p}_prog', x0 + 220, y0 + 360, 370, c['step'], CR_NAMES, h=30, size=11)
    cs.button(f'{p}_fp', x0 + 420, y0 + 420, 170, 40, 'Faceplate', pop, size=14)
screens.append(cs)

# Filter presses ------------------------------------------------------------------
fs = Screen('filter_presses', 'Filter presses')
header(fs, 'Membrane filter presses FP-201A/B/C: fill, squeeze, blow, cake discharge')
for k, x_ in enumerate(PRESSES):
    f = FP[x_]
    y0 = 84 + k * 330
    p = f'f{x_}'
    pop = [{'do': 'open', 'screen': f'fp201{x_}_faceplate', 'as': 'popup'}]
    fs.rect(f'{p}_card', 30, y0, 1860, 316)
    fs.text(f'{p}_n', 50, y0 + 10, 300, 30, f['name'], 22, fontWeight='bold')
    fs.value(f'{p}_cy', 220, y0 + 14, 220, 24, f['cycle'], 'cycle %05.0f', 14, color=MUTED)
    fs.text(f'{p}_st', 440, y0 + 12, 260, 28, 'IDLE', 13, align='center', fontWeight='bold', color='#ffffff',
            background=MUTED, bindings={'text': step_banner_expr(f['step'], FP_NAMES)})
    press_drawing(fs, p, 50, y0 + 60, 650, 170, f, actions=pop)
    cr_steps_bar(fs, f'{p}_prog', 50, y0 + 260, 650, f['step'], FP_NAMES, h=34, size=12)
    rows_ = [('Feed pressure', f['feed'], '%.2f bar'), ('Squeeze pressure', f['sq'], '%.1f bar'),
             ('Olein filtrate flow', f['flow'], '%.1f m³/h'), ('Filtrate this cycle', f['filtrate'], '%.1f m³'),
             ('Blow air', f['air'], '%.1f bar'), ('Closing hydraulics', f['hyd'], '%.0f bar'),
             ('Time in step', f['step_min'], '%.1f min')]
    for j, (lab, r, fmt) in enumerate(rows_):
        yy = y0 + 54 + j * 34
        fs.text(f'{p}_r{j}_l', 740, yy, 220, 30, lab, 15, color=MUTED)
        b = {'color': mp(v(r), [{'op': '>=', 'v': 16, 'out': ALARM}], INK)} if lab == 'Squeeze pressure' else {}
        fs.value(f'{p}_r{j}_v', 960, yy, 170, 30, r, fmt, 18, align='right', bindings=b)
    # squeeze pressure bar (scale animation)
    fs.text(f'{p}_sqbar_l', 1160, y0 + 54, 240, 24, 'Squeeze 0-30 bar', 13, color=MUTED)
    fs.rect(f'{p}_sqbar_bg', 1160, y0 + 80, 40, 210, fill='#ffffff', stroke=STROKE, sw=1, radius=0)
    fs.add(f'{p}_sqbar', 'shape', 1160, y0 + 80, 40, 210, shape='rect', fill=WATER, stroke='none', strokeWidth=0,
           originY=1, bindings={'scaleY': expr(f'clamp({v(f["sq"])} / 30, 0, 1)'),
                                'fill': mp(v(f['sq']), [{'op': '>=', 'v': 16, 'out': ALARM}], WATER)})
    fs.add(f'{p}_sqlim', 'shape', 1150, y0 + 80 + 210 * (1 - 16 / 30), 60, 2, shape='line', points=[[0, 1], [60, 1]],
           stroke=ALARM, strokeWidth=2, dash='dash')
    fs.add(f'{p}_trend', 'trend', 1240, y0 + 50, 620, 250, sensors=[f['sq']],
           lineColor=STROKE, pointsCount=180, showName=True)
    fs.button(f'{p}_fp', 1700, y0 + 10, 170, 36, 'Faceplate', pop, size=14)
screens.append(fs)

# Tank farm -----------------------------------------------------------------------
tf = Screen('tank_farm', 'Tank farm')
header(tf, 'Feed, olein and stearin tanks')
for j, (pid, nm, lt, tt, fill, pmp, pnm, note) in enumerate([
        ('tk101', 'TK-101 feed/melt tank', TK['feed_lt'], TK['feed_tt'], OIL, TK['feed_pump'], 'P-101',
         'RBD palm oil, kept above 60 °C'),
        ('tk301', 'TK-301 olein', TK['olein_lt'], TK['olein_tt'], OIL, TK['olein_pump'], 'P-301', 'filtrate from FP-201A/B/C'),
        ('tk302', 'TK-302 stearin', TK['stearin_lt'], TK['stearin_tt'], STEARIN, TK['stearin_pump'], 'P-302',
         'melted press cake')]):
    x0 = 60 + j * 620
    tf.rect(f'{pid}_card', x0 - 30, 90, 590, 560)
    tf.text(f'{pid}_n', x0, 100, 520, 30, nm, 20, fontWeight='bold')
    tf.text(f'{pid}_note', x0, 130, 520, 22, note, 13, color=MUTED)
    vessel(tf, pid, x0 + 20, 170, 220, 400, lt, fill=fill, label=nm)
    for q in (25, 50, 75):
        yy = 170 + (400 - 220 * 0.35) * (1 - q / 100)
        tf.add(f'{pid}_tick{q}', 'shape', x0 + 240, yy - 1, 16, 2, shape='line', points=[[0, 1], [16, 1]],
               stroke=STROKE, strokeWidth=2)
        tf.text(f'{pid}_tick{q}_t', x0 + 260, yy - 10, 50, 20, f'{q} %', 11, color=MUTED)
    tf.text(f'{pid}_lv_l', x0 + 320, 190, 200, 24, 'Level', 14, color=MUTED)
    tf.value(f'{pid}_lv', x0 + 320, 214, 200, 40, lt, '%.1f %%', 30, fontWeight='bold',
             bindings={'color': mp(v(lt), [{'op': '>=', 'v': 88, 'out': ALARM}], INK)})
    tf.text(f'{pid}_tt_l', x0 + 320, 270, 200, 24, 'Temperature', 14, color=MUTED)
    tf.value(f'{pid}_tt', x0 + 320, 294, 200, 40, tt, '%.1f °C', 30, fontWeight='bold')
    pump(tf, pid + 'p', x0 + 360, 470, pmp, pnm)
    tf.line(f'{pid}_out', 0, 0, [[x0 + 130, 570], [x0 + 130, 600], [x0 + 340, 600], [x0 + 340, 492], [x0 + 360, 492]], sw=5)
    tf.line(f'{pid}_dis', 0, 0, [[x0 + 404, 492], [x0 + 520, 492]], sw=5)
    tf.text(f'{pid}_dest', x0 + 420, 500, 120, 20, 'to storage ›' if pid != 'tk101' else 'to CR-101…106 ›', 11,
            color=MUTED)
    tf.text(f'{pid}_ps', x0 + 330, 540, 200, 22, 'STOPPED', 13, fontWeight='bold',
            bindings={'text': mp(v(pmp), [{'op': '>=', 'v': 1, 'out': 'RUNNING'}], 'STOPPED')})
    tf.add(f'{pid}_trend', 'trend', x0 - 20, 670, 570, 380, sensors=[lt], lineColor=STROKE, pointsCount=180,
           showName=True)
screens.append(tf)

# Utilities -------------------------------------------------------------------------
ut = Screen('utilities', 'Utilities')
header(ut, 'Cooling water, chilled water, hot water, compressed air, power')
blocks = [
    ('CT-501 cooling tower', [('Supply', UT['cws'], '%.1f °C'), ('Return', UT['cwr'], '%.1f °C')],
     [('P-501 cooling water pump', UT['cw_pump'], UT['cw_trip'])], 'Cool 1 of every crystalliser'),
    ('CH-502 chiller', [('Supply', UT['chws'], '%.1f °C'), ('Return', UT['chwr'], '%.1f °C'),
                        ('Power', UT['ch_kw'], '%.0f kW'), ('Thermal energy', UT['chw_kwh'], '%.0f kWh')],
     [('CH-502 running', UT['ch_run'], None)], 'Cool 2 and hold'),
    ('HW-503 hot water', [('Supply', UT['hw'], '%.1f °C')], [], 'Feed melting and the Heat step'),
    ('AC-504 compressed air', [('Header', UT['air'], '%.2f bar')], [], 'Core blow, valves'),
    ('EM-505 plant meter', [('Power', UT['plant_kw'], '%.0f kW'), ('Energy', UT['plant_kwh'], '%.0f kWh')], [],
     'Whole fractionation line'),
]
for j, (title, vals, motors, used) in enumerate(blocks):
    col, row = j % 3, j // 3
    x0, y0 = 30 + col * 630, 84 + row * 330
    ut.rect(f'u{j}_card', x0, y0, 610, 316)
    ut.text(f'u{j}_n', x0 + 20, y0 + 10, 560, 30, title, 20, fontWeight='bold')
    ut.text(f'u{j}_used', x0 + 20, y0 + 40, 560, 22, f'Used by: {used}', 13, color=MUTED)
    for i, (lab, r, fmt) in enumerate(vals):
        ut.text(f'u{j}_{i}_l', x0 + 20, y0 + 80 + i * 44, 260, 36, lab, 16, color=MUTED)
        ut.value(f'u{j}_{i}_v', x0 + 280, y0 + 80 + i * 44, 300, 36, r, fmt, 24, align='right', fontWeight='bold')
    for i, (lab, run, trip) in enumerate(motors):
        yy = y0 + 256 + i * 50
        motor(ut, f'u{j}_m{i}', x0 + 20, yy, 40, run, trip, label=lab)
        ut.text(f'u{j}_m{i}_l', x0 + 76, yy + 6, 380, 28, lab, 15)
        if trip:
            ut.text(f'u{j}_m{i}_trip', x0 + 440, yy + 4, 150, 30, 'TRIP', 13, align='center', fontWeight='bold',
                    color='#ffffff', background=ALARM, bindings={'visible': bind(trip), 'blink': bind(trip)})
for j, r in enumerate([UT['cws'], UT['chws'], UT['air']]):
    ut.add(f'u_trend{j}', 'trend', 30 + j * 630, 750, 610, 310, sensors=[r], lineColor=STROKE, pointsCount=180,
           showName=True)
ut.add('u_trend3', 'trend', 1290, 414, 600, 316, sensors=[UT['plant_kw']], lineColor=STROKE, pointsCount=180,
       showName=True)
screens.append(ut)

# Alarms and trends ----------------------------------------------------------------
at = Screen('alarms_trends', 'Alarms & trends')
header(at, 'Annunciator of every alarmed tag, and process trends')
# One tile per alarmed tag: grey when normal, amber at a warning limit, red and
# blinking at a critical one (the limits are the tag's own). A click opens the
# screen the equipment is on.
SCREEN_OF = [('cr1', 'crystallisers'), ('fp2', 'filter_presses'), ('tk', 'tank_farm'), ('p101', 'tank_farm'),
             ('p30', 'tank_farm'), ('kpi', 'frac')]
alarmed = [t for t in tags if t.get('alarm')]
cols, tw, th = 8, 226, 48
for j, t in enumerate(alarmed):
    a, r = t['alarm'], ref(t['key'], t['device'])
    crit = []
    warn = []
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
           blinkFill='#ffffff', label=t['name'], actions=[{'do': 'open', 'screen': target, 'as': 'replace'}],
           bindings={'fill': mp(sev, [{'op': '>=', 'v': 2, 'out': ALARM}, {'op': '>=', 'v': 1, 'out': WARN}], '#ffffff'),
                     'blink': expr(f'({sev}) >= 2')})
    short = t['name'].replace(' temperature', ' temp.').replace(' pressure', ' press.')
    at.text(f'an{j}_t', x0 + 6, y0 + 2, tw - 12, 24, short, 12, fontWeight='bold',
            bindings={'color': mp(sev, [{'op': '>=', 'v': 2, 'out': '#ffffff'}], INK)})
    unit = t['unit'].replace('%', '%%')
    fmt = ('%.0f' if t['decimals'] == 0 else '%.1f') + (f' {unit}' if unit else '')
    at.value(f'an{j}_v', x0 + 6, y0 + 24, tw - 12, 20, r, fmt, 12,
             bindings={'color': mp(sev, [{'op': '>=', 'v': 2, 'out': '#ffffff'}], MUTED)})
rows_used = (len(alarmed) + cols - 1) // cols
ty = 84 + rows_used * (th + 6) + 12
trends = [CR_SEQ[101]['pv'], CR_SEQ[104]['pv'], FP['a']['sq'], FP['c']['sq'], UT['chws'], UT['cws'],
          TK['olein_lt'], UT['plant_kw']]
trend_h = (1080 - ty - 30) // 2
for j, r in enumerate(trends):
    col, row = j % 4, j // 4
    at.add(f'trend{j}', 'trend', 30 + col * 470, ty + row * (trend_h + 10), 450, trend_h, sensors=[r],
           lineColor=STROKE, pointsCount=180, showName=True)
screens.append(at)

# Popups: crystalliser faceplates -----------------------------------------------------
for n in CRS:
    c = CR_SEQ[n]
    s = Screen(f'cr{n}_faceplate', f'CR-{n} faceplate', kind='popup', w=560, h=620, x=680, y=200,
               title=f'Crystalliser CR-{n}', background=PANEL)
    s.text('st', 20, 12, 330, 32, 'IDLE', 20, fontWeight='bold', bindings={'text': step_banner_expr(c['step'], CR_NAMES)})
    s.value('bt', 360, 16, 180, 26, c['batch'], 'batch %04.0f', 15, align='right', color=MUTED)
    s.value('tm', 20, 46, 300, 24, c['step_min'], '%.1f min in this step', 14, color=MUTED)
    tic_box(s, 'tic', 20, 80, n, c['pv'], c['sp'], c['cv'])
    for j, (lab, r, fmt) in enumerate([('Level', c['lt'], '%.0f %%'), ('Coil water in', c['water'], '%.1f °C'),
                                       ('Agitator', c['rpm'], '%.0f rpm'), ('Agitator current', c['amps'], '%.1f A'),
                                       ('Batch energy', c['energy'], '%.0f kWh')]):
        s.text(f'r{j}_l', 210, 80 + j * 28, 180, 24, lab, 14, color=MUTED)
        s.value(f'r{j}_v', 380, 80 + j * 28, 160, 24, r, fmt, 15, align='right')
    s.text('prog_h', 20, 232, 400, 22, 'Program', 14, fontWeight='bold')
    for i, name in enumerate(CR_NAMES[1:], start=1):
        yy = 256 + (i - 1) * 30
        s.add(f'p{i}', 'shape', 20, yy, 520, 26, shape='rect', stroke=PANEL_LINE, strokeWidth=1, fill='#ffffff',
              bindings={'fill': mp(v(c['step']), [{'op': '==', 'v': i, 'out': DARK}], '#ffffff')})
        s.text(f'p{i}_t', 30, yy, 360, 26, f'{i}  {name}', 13,
               bindings={'color': mp(v(c['step']), [{'op': '==', 'v': i, 'out': '#ffffff'}], INK)})
        s.text(f'p{i}_d', 390, yy, 140, 26, f'{dict(CR_STEPS)[name] // 60} min (sim)', 12, align='right',
               bindings={'color': mp(v(c['step']), [{'op': '==', 'v': i, 'out': '#ffffff'}], MUTED)})
    s.text('mode', 20, 446, 250, 26, 'AUTO', 14, fontWeight='bold',
           bindings={'text': mp(v(c['mode']), [{'op': '>=', 'v': 1, 'out': 'MANUAL'}], 'AUTO')})
    s.button('auto', 20, 476, 120, 40, 'Auto', [{'do': 'write', 'tag': c['mode'], 'mode': 'reset', 'confirm': True}])
    s.button('manual', 150, 476, 120, 40, 'Manual', [{'do': 'write', 'tag': c['mode'], 'mode': 'set', 'confirm': True}])
    s.button('hold', 290, 476, 120, 40, 'Hold', [{'do': 'write', 'tag': c['hold'], 'mode': 'set', 'confirm': True}])
    s.button('resume', 420, 476, 120, 40, 'Resume', [{'do': 'write', 'tag': c['hold'], 'mode': 'reset'}])
    s.text('held', 290, 446, 250, 26, 'HOLD REQUESTED', 12, fontWeight='bold', color='#ffffff', background=MUTED,
           align='center', bindings={'visible': expr(f'{v(c["hold"])} >= 1')})
    s.text('trip', 20, 530, 520, 30, 'AGITATOR TRIP: reset the motor protection and restart', 13, fontWeight='bold',
           color='#ffffff', background=ALARM, align='center', bindings={'visible': bind(c['trip'])})
    s.button('close', 420, 570, 120, 36, 'Close', [{'do': 'close'}])
    screens.append(s)

# Popups: filter press faceplates ------------------------------------------------------
for x_ in PRESSES:
    f = FP[x_]
    s = Screen(f'fp201{x_}_faceplate', f'{f["name"]} faceplate', kind='popup', w=560, h=560, x=680, y=220,
               title=f'Filter press {f["name"]}', background=PANEL)
    s.text('st', 20, 12, 330, 32, 'IDLE', 20, fontWeight='bold', bindings={'text': step_banner_expr(f['step'], FP_NAMES)})
    s.value('cy', 360, 16, 180, 26, f['cycle'], 'cycle %05.0f', 15, align='right', color=MUTED)
    s.value('tm', 20, 46, 300, 24, f['step_min'], '%.1f min in this step', 14, color=MUTED)
    for j, (lab, r, fmt) in enumerate([('Feed pressure', f['feed'], '%.2f bar'), ('Squeeze pressure', f['sq'], '%.1f bar'),
                                       ('Filtrate flow', f['flow'], '%.1f m³/h'), ('Filtrate this cycle', f['filtrate'], '%.1f m³'),
                                       ('Blow air', f['air'], '%.1f bar'), ('Closing hydraulics', f['hyd'], '%.0f bar')]):
        s.text(f'r{j}_l', 20, 80 + j * 30, 260, 26, lab, 15, color=MUTED)
        s.value(f'r{j}_v', 300, 80 + j * 30, 240, 26, r, fmt, 17, align='right')
    s.text('prog_h', 20, 268, 400, 22, 'Cycle', 14, fontWeight='bold')
    for i, name in enumerate(FP_NAMES[1:], start=1):
        yy = 292 + (i - 1) * 30
        s.add(f'p{i}', 'shape', 20, yy, 520, 26, shape='rect', stroke=PANEL_LINE, strokeWidth=1, fill='#ffffff',
              bindings={'fill': mp(v(f['step']), [{'op': '==', 'v': i, 'out': DARK}], '#ffffff')})
        s.text(f'p{i}_t', 30, yy, 480, 26, f'{i}  {name}', 13,
               bindings={'color': mp(v(f['step']), [{'op': '==', 'v': i, 'out': '#ffffff'}], INK)})
    s.button('auto', 20, 452, 120, 40, 'Auto', [{'do': 'write', 'tag': f['mode'], 'mode': 'reset', 'confirm': True}])
    s.button('manual', 150, 452, 120, 40, 'Manual', [{'do': 'write', 'tag': f['mode'], 'mode': 'set', 'confirm': True}])
    s.button('hold', 290, 452, 120, 40, 'Hold', [{'do': 'write', 'tag': f['hold'], 'mode': 'set', 'confirm': True}])
    s.button('resume', 420, 452, 120, 40, 'Resume', [{'do': 'write', 'tag': f['hold'], 'mode': 'reset'}])
    s.button('close', 420, 508, 120, 36, 'Close', [{'do': 'close'}])
    screens.append(s)

# Popup: recipe ---------------------------------------------------------------------------
rc = Screen('recipe', 'Recipe', kind='popup', w=620, h=600, x=650, y=150, title='Recipe parameters', background=PANEL)
rc.text('h', 20, 10, 580, 26, 'Load a recipe under Recipes; adjust single values here.', 13, color=MUTED, wrap=True)
rc.value('num', 20, 40, 580, 30, RCP['number'], 'Recipe %.0f in use', 18, fontWeight='bold', fontFamily=None)
for j, (key, lab, fmt, lo, hi, dec) in enumerate([
        ('heat', 'Heat (erase crystal memory) to', '%.1f °C', 50, 80, 1),
        ('cool1', 'Cool 1 end temperature', '%.1f °C', 20, 50, 1),
        ('final', 'Final crystallisation temperature', '%.1f °C', 5, 30, 1),
        ('cool1_min', 'Cool 1 time', '%.0f min', 10, 300, 0),
        ('cool2_min', 'Cool 2 time', '%.0f min', 10, 600, 0),
        ('hold_min', 'Hold time', '%.0f min', 0, 600, 0),
        ('agit', 'Agitator speed in crystallisation', '%.0f rpm', 5, 60, 0),
        ('sq_bar', 'Squeeze pressure', '%.1f bar', 2, 30, 1),
        ('sq_min', 'Squeeze time', '%.0f min', 1, 60, 0),
        ('blow_min', 'Core blow time', '%.0f min', 0, 20, 0)]):
    yy = 84 + j * 42
    rc.text(f'{key}_l', 20, yy, 360, 34, lab, 15, color=MUTED)
    rc.rect(f'{key}_box', 400, yy, 200, 34, fill='#ffffff', stroke=STROKE, sw=1, radius=3, label=lab,
            actions=[{'do': 'input', 'tag': RCP[key], 'min': lo, 'max': hi, 'decimals': dec,
                      'prompt': f'{lab} ({lo}-{hi})'}])
    rc.value(f'{key}_v', 400, yy, 190, 34, RCP[key], fmt, 17, align='right')
rc.button('close', 480, 510, 120, 40, 'Close', [{'do': 'close'}])
screens.append(rc)

# 3D plant ---------------------------------------------------------------------
# Metres; x east, z south (the camera looks north). Flow left to right: feed
# tank, six crystallisers, three filter presses, olein and stearin tanks;
# utilities in front.
def any_of(conds):
    return ' || '.join(f'({c})' for c in conds)


sc = s3.Scene3D(SCENE, '3D plant', 'Dry fractionation · Line 1 · 3D', devices=['frac', 'internal'], overview='frac',
                camera={'pos': [15, 26, 40], 'target': [13, 1, 0]})
sc.area('feed', 'Feed tank', -23, -2, 10, 11, screen='tank_farm', subtitle='TK-101, P-101',
        camera={'pos': [-16, 10, 14], 'target': [-23, 3, -2.5]})
sc.area('crystallisers', 'Crystallisers', 0, -2.5, 32, 10, screen='crystallisers', subtitle='CR-101 to CR-106',
        camera={'pos': [6, 15, 20], 'target': [0, 4, -3]})
sc.area('presses', 'Filter presses', 25, -4.5, 12, 12, screen='filter_presses', subtitle='FP-201A to C',
        camera={'pos': [29, 9, 8], 'target': [25, 1.2, -4.5]})
sc.area('products', 'Olein & stearin', 41, -2, 12, 12, screen='tank_farm', subtitle='TK-301, TK-302',
        camera={'pos': [47, 11, 13], 'target': [41, 3, -2.5]})
sc.area('utilities', 'Utilities', 4, 12, 30, 8, screen='utilities', subtitle='cooling, chilled and hot water, air',
        camera={'pos': [8, 11, 28], 'target': [4, 1.5, 12]})

PIPE_Y, HDR_Y = 0.6, 8.8
# Feed tank and pump
sc.model('tk101', 'tank', -23, -3, 5, 5, 7.5, label='TK-101 feed', sensors=[TK['feed_lt'], TK['feed_tt']],
         actions=[{'do': 'open', 'screen': 'tank_farm', 'as': 'replace'}],
         bindings={'level': s3.bind(TK['feed_lt']), 'value': s3.bind(TK['feed_lt']), 'value2': s3.bind(TK['feed_tt'])},
         format='%.0f %%', format2='%.1f °C', color=s3.OIL)
sc.model('p101', 'pump', -19, -0.4, 1.8, 0.8, minor=True, label='P-101', sensors=[TK['feed_pump']],
         bindings={'state': s3.state_of(TK['feed_pump'])})
sc.pipe('feed_suct', [[-20.6, 0.5, -3], [-20.6, 0.5, -0.4], [-19.7, 0.5, -0.4]], flow=s3.expr(f"{v(TK['feed_pump'])} > 0"),
        color=s3.OIL)
sc.pipe('feed_hdr', [[-19.6, 0.95, -0.4], [-19.6, HDR_Y, -0.4], [-19.6, HDR_Y, -4.8], [12.9, HDR_Y, -4.8]],
        flow=s3.expr(f"{v(TK['feed_pump'])} > 0"), color=s3.OIL)
# Crystallisers
for i, n in enumerate(CRS):
    c = CR_SEQ[n]
    x = -12.5 + i * 5
    step = v(c['step'])
    sc.model(f'cr{n}', 'crystalliser', x, -3, 3.4, 3.4, 8.2, label=f'CR-{n}',
             sensors=[c['pv'], c['lt'], c['amps'], c['trip']], actions=s3.popup(f'cr{n}_faceplate'),
             bindings={
                 'level': s3.bind(c['lt']),
                 'state': s3.expr(f'{v(c["trip"])} > 0 ? "fault" : ({step} > 0 && {v(c["run"])} > 0 ? "running" : "stopped")'),
                 'value': s3.bind(c['pv']),
                 'value2': s3.names_of(c['step'], [n_.split(' (')[0] for n_ in CR_NAMES], 'Idle'),
                 # Crystal slurry turns paler as the stearin crystallises.
                 'color': s3.mp(step, [{'op': '>=', 'v': 4, 'out': '#d9c992'}, {'op': '>=', 'v': 3, 'out': '#cfb873'}], s3.OIL),
             }, format='%.1f °C')
    sc.pipe(f'cr{n}_in', [[x, HDR_Y, -4.8], [x, HDR_Y, -3.6], [x, 7.9, -3.6]], size=0.11,
            flow=s3.expr(f'{step} == 1'), color=s3.OIL)
    sc.pipe(f'cr{n}_out', [[x, 1.2, -3], [x, PIPE_Y, -3], [x, PIPE_Y, -0.9]], size=0.12,
            flow=s3.expr(f'{step} == 6'), color='#d9c992')
FILTERING = any_of(f'{v(CR_SEQ[n]["step"])} == 6' for n in CRS)
sc.pipe('slurry_hdr', [[-12.5, PIPE_Y, -0.9], [20.0, PIPE_Y, -0.9], [20.0, PIPE_Y, 0.4], [28.5, PIPE_Y, 0.4]],
        flow=s3.expr(FILTERING), color='#d9c992')
# Filter presses, side by side, plate packs running north-south (fixed head to the south)
for k, x_ in enumerate(PRESSES):
    f = FP[x_]
    px = 21.5 + k * 3.5
    st = v(f['step'])
    sc.model(f'fp201{x_}', 'filter_press', px, -4.5, 7, 2.2, 2.6, rot=90, label=f['name'], count=46,
             sensors=[f['feed'], f['sq']], actions=s3.popup(f'fp201{x_}_faceplate'),
             bindings={
                 'state': s3.expr(f'{st} > 0 ? "running" : "stopped"'),
                 'open': s3.expr(f'{v(f["plates"])} > 0 ? 1 : 0'),
                 'value': s3.names_of(f['step'], [n_.split(' (')[0] for n_ in FP_NAMES], 'Idle'),
                 'value2': s3.bind(f['flow']),
             }, format2='filtrate %.1f m³/h')
    sc.pipe(f'fp201{x_}_feed', [[px, PIPE_Y, 0.4], [px, 1.5, 0.4], [px, 1.5, -0.6]], size=0.11,
            flow=s3.expr(f'{st} == 1'), color='#d9c992')
    sc.pipe(f'fp201{x_}_filtrate', [[px + 0.6, 0.75, -7.9], [px + 0.6, 0.75, -8.6], [px + 0.6, 0.35, -8.6]], size=0.1,
            flow=s3.expr(f'{v(f["flow"])} > 1'), color=s3.OIL)
OLEIN_FLOW = any_of(f'{v(FP[x_]["flow"])} > 1' for x_ in PRESSES)
sc.pipe('olein_hdr', [[22.1, 0.35, -8.6], [33.5, 0.35, -8.6], [33.5, 0.35, -3], [35.6, 0.35, -3]],
        flow=s3.expr(OLEIN_FLOW), color=s3.OIL)
sc.pipe('stearin_line', [[21, 0.25, -9.8], [44, 0.25, -9.8], [44, 0.25, -5.4]],
        flow=s3.expr(any_of(f'{v(FP[x_]["step"])} == 4' for x_ in PRESSES)), color=s3.STEARIN)
# Olein and stearin tanks
for key, (tx, lt, tt, pump_ref, name, col) in {
    'tk301': (38, TK['olein_lt'], TK['olein_tt'], TK['olein_pump'], 'TK-301 olein', s3.OIL),
    'tk302': (44, TK['stearin_lt'], TK['stearin_tt'], TK['stearin_pump'], 'TK-302 stearin', s3.STEARIN),
}.items():
    sc.model(key, 'tank', tx, -3, 4.6, 4.6, 7.5, label=name, sensors=[lt, tt],
             actions=[{'do': 'open', 'screen': 'tank_farm', 'as': 'replace'}],
             bindings={'level': s3.bind(lt), 'value': s3.bind(lt), 'value2': s3.bind(tt)},
             format='%.0f %%', format2='%.1f °C', color=col)
    pn = 'P-301' if key == 'tk301' else 'P-302'
    sc.model(f'p{key[2:]}', 'pump', tx + 1.2, 2.3, 1.6, 0.7, minor=True, label=pn, sensors=[pump_ref],
             bindings={'state': s3.state_of(pump_ref)})
    sc.pipe(f'{key}_out', [[tx + 0.6, 0.45, -0.7], [tx + 0.6, 0.45, 2.3], [tx + 0.5, 0.45, 2.3]], size=0.1,
            flow=s3.expr(f'{v(pump_ref)} > 0'), color=col)
    sc.pipe(f'{key}_ship', [[tx + 1.2, 0.85, 2.3], [tx + 1.2, 0.85, 4.6], [49, 0.85, 4.6]], size=0.1,
            flow=s3.expr(f'{v(pump_ref)} > 0'), color=col)
# Utilities
sc.model('ct501', 'cooling_tower', -8, 12, 6, 4, 4.6, label='CT-501 cooling tower', count=2,
         sensors=[UT['cws'], UT['cw_trip']],
         bindings={'state': s3.state_of(UT['cw_pump'], UT['cw_trip']), 'value': s3.bind(UT['cws'])}, format='%.1f °C')
sc.model('p501', 'pump', -3.2, 12.6, 1.8, 0.8, minor=True, label='P-501', sensors=[UT['cw_pump'], UT['cw_trip']],
         bindings={'state': s3.state_of(UT['cw_pump'], UT['cw_trip'])})
sc.model('ch502', 'compressor', 3.5, 12, 5, 2.4, 2.4, label='CH-502 chiller', sensors=[UT['chws'], UT['ch_kw']],
         bindings={'state': s3.state_of(UT['ch_run']), 'value': s3.bind(UT['chws']), 'value2': s3.bind(UT['ch_kw'])},
         format='%.1f °C', format2='%.0f kW')
sc.model('hw503', 'boiler', 11, 12, 5, 2.2, 2.6, label='HW-503 hot water', sensors=[UT['hw']],
         bindings={'state': s3.expr(f"{v(UT['hw'])} > 70 ? \"running\" : \"stopped\""), 'value': s3.bind(UT['hw'])},
         format='%.1f °C')
sc.model('ac504', 'compressor', 17, 12.3, 2.6, 1.4, 1.7, minor=True, label='AC-504 air', sensors=[UT['air']],
         bindings={'state': s3.expr(f"{v(UT['air'])} > 5 ? \"running\" : \"stopped\""), 'value': s3.bind(UT['air'])},
         format='%.2f bar')
COOL1 = any_of(f'{v(CR_SEQ[n]["step"])} == 3' for n in CRS)
COOL2 = any_of(f'{v(CR_SEQ[n]["step"])} == 4' for n in CRS)
sc.pipe('cw_supply', [[-2.4, 0.95, 12.6], [-2.4, 3.2, 12.6], [-2.4, 3.2, -0.6], [-13.8, 3.2, -0.6]],
        flow=s3.expr(f"{v(UT['cw_pump'])} > 0 && ({COOL1})"), color=s3.WATER)
sc.pipe('cw_supply_e', [[-2.4, 3.2, -0.6], [13.8, 3.2, -0.6]], flow=s3.expr(f"{v(UT['cw_pump'])} > 0 && ({COOL1})"),
        color=s3.WATER)
sc.pipe('chw_supply', [[3.5, 2.5, 10.8], [3.5, 4.0, 10.8], [3.5, 4.0, -0.3], [-13.8, 4.0, -0.3]],
        flow=s3.expr(f"{v(UT['ch_run'])} > 0 && ({COOL2})"), color=s3.CHILLED)
sc.pipe('chw_supply_e', [[3.5, 4.0, -0.3], [13.8, 4.0, -0.3]], flow=s3.expr(f"{v(UT['ch_run'])} > 0 && ({COOL2})"),
        color=s3.CHILLED)
sc.kpi('k_yield', 'Olein yield', KPI['yield_avg'], '%', '%.1f')
sc.kpi('k_olein', 'Olein', KPI['olein_rate'], 't/h', '%.1f')
sc.kpi('k_sec', 'Electricity', KPI['sec'], 'kWh/t', '%.1f')
sc.kpi('k_power', 'Plant power', UT['plant_kw'], 'kW', '%.0f')

# Initial recipe values: the first recipe
first = RECIPES[0][3]
for t in tags:
    if t['device'] == 'internal' and t['key'] in first:
        t['base'] = float(first[t['key']])
    if t['device'] == 'internal' and t['key'] == 'rcp_number':
        t['base'] = 1.0

doc = {
    'format': 'voltrus-project/1',
    'modbus_devices': [{
        'id': DEV, 'name': 'Fractionation PLC (simulated)', 'ip': '127.0.0.1', 'port': 502, 'unit_id': 1,
        'interval_ms': 1000, 'endianness': 'big', 'enabled': True, 'registers': registers,
    }],
    'sim_profiles': [{'name': SIM, 'data_type': 'registers', 'config': sim}],
    'tags': tags,
    'screens': [s.doc() for s in screens] + [sc.doc(Screen.count + 1)],
    'recipes': [{'name': nm, 'category': 'Dry fractionation', 'device_id': 'internal', 'version': 1,
                 'description': desc, 'values': {**vals, 'rcp_number': num}} for nm, num, desc, vals in RECIPES],
}

HEADER = """\
# Voltrus industry template: edible-oil dry fractionation (docs/templates.md).
# Generated by templates/tools/dry_fractionation.py; edit the generator, not this file.
# Equipment, tag names, screens and figures are invented from general process
# knowledge. The plant is simulated (device `frac`, simulation profile
# `dry-fractionation`), time-compressed: a crystalliser batch takes 36 minutes.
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
    print(f'{out}: {len(tags)} tags, {len(registers)} registers, {len(screens)} screens, {n_rows} parts')
