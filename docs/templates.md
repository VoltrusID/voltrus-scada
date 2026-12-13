# Industry templates

An industry template is a whole Voltrus project for one kind of plant: a
device, tags with units and ranges, alarms with operator actions, history,
screens and popups drawn from [screen parts](screen-format.md), recipes, and
the batch definitions the Integrator reports read. It runs on a simulated PLC,
so a new user sees a working plant before connecting anything, and an
integrator starts a real job from it instead of from an empty screen.

Templates are free in every edition. The batch, shift and daily PDF reports
that read them are part of the Integrator edition (Enterprise add-on), like the
other PDF reports.

| Template | id | What is in it |
|---|---|---|
| Edible-oil dry fractionation | `dry-fractionation` | feed/melt tank TK-101, six batch crystallisers CR-101…106, three membrane filter presses FP-201A/B/C, olein and stearin tanks TK-301/TK-302, utilities (cooling tower, chiller, hot water, compressed air, plant meter) |
| Edible-oil physical refinery | `physical-refinery` | crude tanks and day tank TK-111, acid degumming, bleaching (earth dosing, bleacher B-301 under vacuum), leaf filters F-401A/B and polishing filter F-402, deodoriser/deacidifier C-501/D-502 with heat recovery and thermal-oil heater, ice-condensing vacuum system, FAD scrubber, RBD oil cooling and storage, utilities (steam, thermal oil, cooling water, nitrogen, air, power) |

Planned next: CIP with ammonia refrigeration.

## Creating a project from a template

**Web:** System › Wizard › *Industry templates* (also at the top of System ›
Templates). *Preview changes* shows what would be created; *Create project*
applies it and publishes its screens. Administrators only.

**Command line:**

```
voltrus project templates                                  # list them
voltrus project template dry-fractionation frac.yaml       # write the project file
voltrus project import frac.yaml --dry-run                 # see the plan
voltrus project import frac.yaml --publish                 # apply it
```

**REST** (admin):

| Route | What |
|---|---|
| `GET /api/v1/project-templates` | `{templates: [{id, name, industry, description, highlights, start_screen, counts}]}` |
| `GET /api/v1/project-templates/{id}/project.yaml` | the template's project file |
| `POST /api/v1/project-templates/{id}/apply?dry_run=true` | the plan, nothing written |
| `POST /api/v1/project-templates/{id}/apply?publish=true` | apply (merge) and publish its screens |

A template is applied as a **merge** import of its project file
([project-format.md](project-format.md)): the same validation, configuration
snapshot, design history and publishing rules as any import. Nothing that is
already there is deleted. Applying it twice changes nothing the second time.
The web route and *Create project* also start the template's internal tags
(recipe values, modes) at their template values when they have no value yet;
an import from the command line leaves them empty until a recipe is loaded.

## Dry fractionation

Palm oil (or another fat) is melted, crystallised slowly in batches and
pressed: the liquid olein goes through the filter cloths, the solid stearin
stays in the press as cake. The template models one line:

* **TK-101 feed/melt tank** with feed pump P-101.
* **CR-101…CR-106 batch crystallisers.** Program: Fill, Heat (erase crystal
  memory), Cool 1 with cooling water, Cool 2 with chilled water, Hold (crystal
  growth), Filtration (the slurry goes to a press). Each has a temperature
  controller TIC with PV, program setpoint SV and water valve output CV, the
  coil water inlet temperature, level, agitator speed, current, running and
  trip, batch number, batch energy (chilled water plus agitator), feed, olein
  and stearin tonnes and the olein yield.
* **FP-201A/B/C membrane filter presses.** Cycle: Fill & filtration, Squeeze,
  Core blow, Cake discharge, Close & ready. Feed, squeeze, blow and closing
  hydraulic pressures, filtrate flow and volume, plate pack open, cycle number.
  Press A takes the slurry of CR-101 and CR-104, B of CR-102 and CR-105, C of
  CR-103 and CR-106.
* **TK-301 olein and TK-302 stearin tanks** with transfer pumps P-301/P-302.
* **Utilities:** CT-501 cooling tower and P-501 pump, CH-502 chiller (supply,
  return, power, thermal energy), HW-503 hot water, AC-504 compressed air,
  EM-505 plant power meter.
* **Key figures:** olein yield of the last batches, production rate, specific
  electricity, average cycle times.

Tag keys are `<unit>_<signal>` on device `frac` (`cr101_tic_pv`,
`fp201a_sq_pt`, `tk301_lt`); tag paths are `frac/<area>/<unit>/...`, so
`tags.find({path: 'frac/crystallisers/**'})` and the tag tree group them.
Operator commands and recipe values are internal tags (`cr101_mode`,
`cr101_hold_cmd`, `rcp_final_temp`).

**Screens** (ISA-101 light: grey equipment, colour only for product and
abnormal states): Plant overview, Crystallisers, Filter presses, Tank farm,
Utilities, Alarms & trends, a faceplate popup per crystalliser and press (step
program, controller, Auto/Manual, Hold/Resume with confirmation) and a Recipe
popup (number entry with limits). Every screen has the same navigation bar.

**Alarms** carry ISA-18.2 operator actions. Critical: agitator trip (the batch
sets solid), cooling-water pump trip, high-high oil temperature, squeeze
pressure above the membrane rating, compressed air low-low, tank high-high.
Warning: high agitator current, chilled or cooling water too warm, low hot
water, high feed pressure (cloth blinding), low olein yield, tank levels.

**Recipes** (Recipes, category *Dry fractionation*, written to the internal
recipe tags): Olein IV 56 single stage, Olein IV 58 single stage, Super olein
IV 64 second stage. The simulation follows the recipe's temperatures (heat,
end of Cool 1, final temperature), the agitator speed in crystallisation and
the squeeze pressure; see [Recipes move the simulation](#recipes-move-the-simulation).

### The simulation

Device `frac` is a Modbus device in simulation. The simulation is switched on
by the screen row with the same id (the Plant overview) and uses the profile
`dry-fractionation` of data type `registers`: one waveform per register, on
the wall clock, so every client and a restarted server see the same batch at
the same step.

| Wave | Fields | Use |
|---|---|---|
| `sequence` | `segments` (`[seconds, from, to]` or `{d, from, to, ease}`, `ease: exp` for a cooling curve), `phase`, `vary` + `seed` (a value per cycle; `scale: true` makes it proportional) | step numbers, temperatures, pressures, levels |
| `count` | `period`, `epoch`, `phase`, `start` | batch and cycle numbers |
| `counter` | `rate_per_hour`, `epoch`, `start` | energy meters |
| `constant`, `sinusoidal`, `square_wave`, `step`, `random_walk` | as the whole-device types | utilities, trips |

Every wave also takes `noise` (±, absolute) and `min`/`max`. The plant is
**time-compressed**: a crystalliser batch takes 36 minutes and a press cycle 18
minutes instead of hours. Recipe temperatures, agitator speed and squeeze
pressure move the simulation; recipe times do not (the program keeps its
compressed step times), and operator commands (mode, hold) are stored but do
not stop the simulated sequence.

To connect a real PLC, point device `frac` at it (or replace it with an S7
device of the same tag keys) and take it out of simulation with *Go live*
(`POST /api/v1/devices/frac/go-live`, with its automatic rollback) or
`POST /api/v1/devices/frac/simulate` with `{"simulation_mode": false}`.

### Batch definitions (for reports)

The step tag of each crystalliser and press carries a batch definition in its
`source_config`, which the Integrator batch reports read from the history:

```yaml
source_config:
  batch:
    unit: CR-101
    kind: crystalliser
    steps: [Idle, Fill, Heat, Cool 1 (cooling water), Cool 2 (chilled water), Hold (crystal growth), Filtration]
    start_step: 1            # a batch starts when the step changes to this value
    number: frac/cr101_batch # the batch number tag
    values:                  # per batch, aggregated over the batch's time
    - {name: Olein, tag: frac/cr101_olein_t, agg: max, unit: t, daily: sum}
    - {name: Olein yield, tag: frac/cr101_yield, agg: last, unit: '%', daily: avg}
```

`agg` is `first`, `last`, `min`, `max`, `avg` or `delta` (last minus first, for
meters); `daily` is how the daily report sums a value over the day's batches
(`sum`, `avg`, `min`, `max`). A meter tag with `source_config.report: {daily:
delta, label: ...}` appears in the daily report as that day's consumption.
Any project can use the same keys on its own step tags. Renaming a tag
(key or device) rewrites the refs that name it in every batch and production
definition, so the reports keep finding it.

## Physical refinery

A continuous physical refining line (no caustic neutralisation: the free fatty
acids are distilled off in the deodoriser). Crude palm oil, palm kernel oil or
coconut oil goes in, refined-bleached-deodorised (RBD) oil and fatty acid
distillate (FAD) come out. The template models one line:

* **Crude receiving** (`refinery/receiving/...`): storage tanks TK-101/TK-102,
  transfer pump P-110, day tank TK-111, feed pump P-111 with a trip,
  flow controller FIC-111 (PV, SP, valve), crude FFA analyser AT-111,
  economiser E-111 and steam heater E-112.
* **Degumming**: phosphoric acid tank TK-201 and dosing pump P-201 (kg/h and
  dosage %), high-shear mixer M-201, retention vessel R-201 (level,
  temperature, retention time).
* **Bleaching**: bleaching earth silo SI-301 and dosing screw SC-301 (kg/h and
  dosage %), slurry tank T-301, bleacher B-301 under vacuum (pressure, level,
  sparge steam, contact time, TIC-301 temperature controller).
* **Filtration**: leaf filters F-401A/B that alternate (one filters while the
  other dries, discharges its cake and waits). Cycle: Fill, Precoat &
  recirculation, Filtration, Cake drying (steam blow), Cake discharge,
  Standby; differential pressure, filtrate flow, oil filtered and drying steam
  per cycle, cycle number. Polishing filter F-402 and bleached oil buffer
  TK-411.
* **Deodoriser / deacidifier**: heat recovery E-501 (bleached oil in/out,
  deodorised oil out, recovery %), final heater E-502 on thermal oil with
  TIC-502, packed column C-501 (top pressure, packing dP, top vapour
  temperature), retention trays D-502, stripping steam FIC-503, FFA analyser
  AT-505 on the deodorised oil.
* **Vacuum system**: ice condensers IC-601A/B that alternate (Condensing,
  Defrosting, Cooling down; surface temperature, ice load), booster ejector
  EJ-602 (motive steam pressure, steam), barometric condenser BC-603,
  second-stage ejector EJ-604, liquid-ring vacuum pump VP-605, brine chiller
  CH-606.
* **FAD scrubber** SC-701 with circulation pump P-701, cooler E-701, FAD
  production (kg/h) and tank TK-711.
* **RBD oil**: cooler E-801, citric acid dosing P-802, polishing filter
  F-802, flow FT-801, storage tanks TK-811/TK-812 (one receives, the other
  dispatches) under a nitrogen blanket.
* **Utilities**: boiler B-901 (header pressure, flow, meter, trip), thermal
  oil heater TH-902 (supply, return, duty, firing, heat meter), cooling tower
  CT-903 with pump P-903, nitrogen N2-905 (pressure, purity), instrument air
  AC-906, refinery power meter EM-907.
* **Key figures** (simulated as a PLC would compute them): refining loss,
  FFA reduction, bleaching earth, steam and electricity per tonne.

Tag keys are `<unit>_<signal>` on device `refinery` (`fic111_pv`,
`c501_top_pt`, `at505_ffa`, `f401a_dp`); paths are `refinery/<area>/<unit>/...`.
Operator values are internal tags: the recipe (`rcp_feed_tph`,
`rcp_deo_temp`, ...), modes and hold requests (`f401a_mode`, `tic502_mode`).

**Screens:** Overview (the whole line, key figures, utilities, a vacuum
trend), Pretreatment, Filtration, Deodoriser (with the FAD scrubber), Vacuum,
RBD & storage, Utilities, Alarms & trends, all with the same navigation bar.
Popups: FIC-111 and TIC-502 faceplates (setpoint entry writes the recipe
value, which the simulation follows), B-301 bleacher, F-401A/B leaf filters
(cycle, Auto/Manual, Hold/Resume with confirmation), vacuum, and the Recipe.

**Alarms** carry operator actions. Critical: deodoriser vacuum above 6 mbar,
deodoriser temperature above 275 °C, FFA out above 0.1 %, leaf filter dP
above 4 bar, bleacher vacuum lost, pump and boiler trips, brine too warm,
motive steam, instrument air and nitrogen purity low-low, tank high-high.
Warning: vacuum above 4 mbar, temperature above 268 °C, FFA above 0.08 %,
polishing filters blocked, earth silo and acid tank low, day tank low, RBD
oil to storage too hot, cooling water too warm, and more. The simulation
shows some on purpose: a vacuum upset every 3 hours (the FFA analyser follows
a few minutes later), a heater overshoot every 4 hours, the earth silo
running low before each refill, and leaf filter B sometimes finishing a cycle
with a full cake.

**Recipes** (category *Physical refinery*): Crude palm oil standard, Crude
palm oil high FFA, Crude palm kernel oil, Crude coconut oil. Each sets the
feed rate, the crude's nominal FFA, acid and earth dosage, bleaching and
deodoriser temperatures, stripping steam, citric acid and the RBD FFA
specification, and the simulation follows them: flows, dosing, temperatures,
FAD, RBD rate and loss change with the grade.

The simulation is continuous on the wall clock. Leaf filter and ice
condenser cycles are time-compressed (40 and 60 minutes); everything else runs
at real rates. Meters (`b901_t`, `th902_kwh`, `em907_kwh`) count at the first
grade's rate; the production reports integrate the flows instead, so they
follow the grade.

### Production definitions (for reports)

A continuous line has no batches; its reports are per shift and per
production day. One tag of the line (here `ln_on_line`) carries a production
definition in its `source_config`, which the Integrator production reports
read from the history:

```yaml
source_config:
  production:
    line: Refinery line 1
    kind: physical_refinery
    shifts: [{name: Shift 1, start: '06:00'}, {name: Shift 2, start: '14:00'}, {name: Shift 3, start: '22:00'}]
    running: refinery/ln_on_line      # minutes running = time this tag is 1
    values:
    - {id: feed, name: Crude oil fed, tag: refinery/fic111_pv, agg: integral, unit: t}
    - {id: fad, name: Fatty acid distillate, tag: refinery/fad_kgh, agg: integral, unit: t, scale: 0.001}
    - {id: ffa_out, name: FFA out (RBD), tag: refinery/at505_ffa, agg: avg, unit: '%', decimals: 3}
    - {id: vac_off, name: Vacuum above 4 mbar, tag: refinery/c501_top_pt, agg: time_above, limit: 4}
    derived:
    - {name: Refining loss, op: pct_drop, of: [feed, rbd], unit: '%'}           # 100 × (a − b) / a
    - {name: Bleaching earth per tonne, op: ratio, of: [be, feed], unit: kg/t}  # a / b × scale
```

`agg` is `integral` (a rate per hour summed over time: t/h gives t, kW gives
kWh, times `scale`), `avg` (time-weighted), `min`, `max`, `first`, `last`,
`delta` (a meter) or `time_above`/`time_below` (minutes past `limit`).
`derived` figures use the period's values by `id`: `ratio` (a / b × `scale`)
or `pct_drop` (100 × (a − b) / a). The production day starts with the first
shift. Give the tags a history heartbeat (`history_max_interval_secs`): the
reports hold a sample for at most 15 minutes.

## Recipes move the simulation

A number in a `registers` simulation can follow tags instead of being fixed:

```yaml
cr101_tic_sp:
  wave: sequence
  segments:
  - [600, {tag: internal/rcp_cool1_end, or: 38}, {tag: internal/rcp_final_temp, or: 20.5}]
fic111_pv:
  wave: sinusoidal
  center: {expr: '{internal/rcp_feed_tph} * 1.0', or: 25}
```

`{tag: <ref>, or: <default>}` is the tag's value, `{expr: '<expression>',
or: <default>}` an expression of tag refs (as in calculated tags); `or` is
used while a tag has no value. The values are read on every poll, so loading
a recipe or typing a setpoint moves the simulated plant at once. Bind levels,
temperatures and rates rather than durations: a waveform runs on the wall
clock, so a new duration jumps the program to another point of its cycle.

## Making a template

Templates live in `templates/<id>/project.yaml`, generated by a script in
`templates/tools/` (edit the script, run it, commit both), and are registered
in `src/project_templates.rs`. Names, tag lists, screens and figures must be
our own: never copy them from a customer project. The unit tests check that
every template imports cleanly, that its simulation covers every register,
that its bindings name its own recipe tags, and that its batch and production
definitions point at its own tags.
