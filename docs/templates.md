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
| Liquid-food plant: CIP and ammonia refrigeration | `liquid-food` | tanker receiving and raw milk silos SI-101…103, recipe mixing tank MX-201 with ingredient dosing, HTST pasteuriser PS-301 (regeneration, heating, holding tube, flow-diversion valve FDV-301, ice-water cooling, homogeniser), buffer tanks and filler; CIP station (caustic, acid, hot-water and recovered-water tanks, circuits CIP-1/CIP-2); ammonia plant (screw compressors C-701…703, evaporative condenser EC-720, receiver HPR-730, pumped recirculator LPR-740, ice-water and glycol chillers E-750/E-760, five leak detectors with ventilation and ESD) |

Each template also has a live **3D plant** (screen *3D plant*, or the *3D
view ›* button in every screen's header): its equipment as simple 3D models
with levels, running/stopped/tripped colours, flowing pipes, value labels and
alarm pulses; a click opens the equipment's faceplate popup; every area is a
camera preset with a link to its 2D screen. See [scene-3d.md](scene-3d.md).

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
`delta` (a meter), `time_above`/`time_below` (minutes past `limit`, times
`scale`) or `count_above` (how many times the value rose above `limit`).
`derived` figures use the period's values by `id`: `ratio` (a / b × `scale`)
or `pct_drop` (100 × (a − b) / a). The production day starts with the first
shift. Give the tags a history heartbeat (`history_max_interval_secs`): the
reports hold a sample for at most 15 minutes.

## Liquid-food plant: CIP and ammonia refrigeration

A dairy or drinks plant in three parts, on one simulated PLC (device and
overview screen `food`). Its schedule repeats daily (00:00 UTC), most of it
every 12 hours.

**Process.** Tankers unload through P-101 and the plate cooler E-101 into
three 30 m³ raw milk silos SI-101…103 (each filled, held, emptied, then
cleaned). The mixing tank MX-201 runs hour-long batches: fill base liquid,
dose ingredients (sugar, flavour or concentrate, stabiliser from the powder
feeder SC-201), mix, QC hold, transfer. The HTST pasteuriser PS-301 runs
from its balance tank BT-301 through regeneration E-301, homogeniser H-301,
the hot-water heating section E-302 and the holding tube; the flow-diversion
valve FDV-301 sends product back to the balance tank whenever the holding
tube outlet TT-304 is below the legal limit (three dips every 12 hours, so
the divert, its alarm and the divert log can be seen), else forward through
regeneration and the ice-water section E-303 to the buffer tanks BT-401/402
and the filler F-501. The pasteuriser stops for its own CIP twice a day.

**CIP station.** Caustic TK-601, acid TK-602, hot-water TK-603 and
recovered-water TK-604 tanks with concentrate dosing; two circuits, CIP-1
for the silos, mixer and buffer tanks and CIP-2 for the pasteuriser and the
receiving and filler lines, each with a supply pump, a steam heater, a
return pump, return temperature and conductivity. The program depends on
the object type (silo, tank, pasteuriser, line):

| Phase | What happens | Return route |
|---|---|---|
| 1 Pre-rinse | recovered water pushes product out | drain |
| 2 Caustic wash | heated caustic; the phase timer starts when the return conductivity shows the front | drain, then the caustic tank (recovery) |
| 3 Intermediate rinse | water pushes the caustic out | caustic tank until the conductivity drops, then drain |
| 4 Acid wash | heated acid, as the caustic | drain, then the acid tank |
| 5 Final rinse | water until the conductivity is clean | acid tank, then the recovered-water tank |
| 6 Hot-water sanitise | tanks, pasteuriser and lines only (silos skip it) | hot-water tank |

While a phase runs the PLC publishes the active program's requirement
(`cipN_req_tt`, `cipN_req_conc`, `cipN_req_hold`) and a hold timer that counts
only while every condition is met. Each CIP circuit's phase tag carries a
batch definition with **checks**, so the Integrator writes a CIP run record
per run with a pass or fail against temperature × time × concentration:

```yaml
source_config:
  batch:
    unit: CIP-1
    kind: cip
    title: CIP run                 # what one record is called
    report_title: Daily CIP summary
    steps: [Idle, Pre-rinse, Caustic wash, Intermediate rinse, Acid wash, Final rinse, Hot-water sanitise]
    start_step: 1
    number: food/cip1_run
    values:
    - {name: Object, tag: food/cip1_object, agg: last, names: ['-', SI-101 Raw milk silo 1, ...]}
    - {name: Water used, tag: food/cip1_water_l, agg: max, unit: L, daily: sum}
    checks:
    - name: Caustic wash
      step: 2
      hold_tag: food/cip1_req_hold          # minutes; or hold_min: 10
      conditions:
      - {name: Return temperature, tag: food/cip1_return_tt, min_tag: food/cip1_req_tt}   # or min: 75
      - {name: Caustic concentration, tag: food/cip1_conc, min_tag: food/cip1_req_conc}
    - name: Hot-water sanitise
      step: 6
      required: food/cip1_san_req           # required when this reads 1 (or true/false)
      hold_tag: food/cip1_req_hold
      conditions: [{name: Return temperature, tag: food/cip1_return_tt, min_tag: food/cip1_req_tt}]
```

A check passes when, during its step, every condition held (each value at
or above its `min`/`min_tag`, at or below its `max`/`max_tag`) for at least
the hold time (cumulative; `continuous: true` counts the longest unbroken
stretch). A required step that never ran fails; one that is not required is
"not in program". `names` turns a code into text in the reports. The same
keys work on any batch definition. One run a day misses its caustic
temperature (CIP-1, SI-102 in the afternoon) and one its acid concentration
(CIP-2, filler line L-501), so the alarms and a failed record can be seen.

The pasteuriser's FDV-301 carries a batch definition too (`kind: divert`,
`title: Divert`, `report_title: Pasteuriser divert log`): each divert is a
record with its lowest holding temperature, the legal limit and the volume
diverted. MX-201's step tag gives the mixing batches.

**Ammonia refrigeration.** Screw compressors C-701 (lead), C-702 (lag) and
C-703 (standby) with slide valves, motor power, suction and discharge
pressure, discharge and oil temperature and oil pressure; the lag starts
when the load needs more than one machine. The saturated suction and
condensing temperatures are computed from the pressures (Antoine equation for
ammonia, `log10` in an expression), and the refrigeration screen plots both
points on the saturation curve. The suction setpoint is a saturated
temperature (`rf_suct_sp`, −8 °C); its pressure follows. The evaporative
condenser EC-720, HP receiver HPR-730 and pumped recirculator LPR-740 feed
the ice-water chiller E-750 (pasteuriser cooling, raw milk cooler) and the
glycol chiller E-760 (silo and buffer tank jackets). Once a day the condenser
spray pump trips and the discharge pressure climbs until C-702 cuts out at
16.5 bar and C-703 takes over.

**Ammonia detection.** AT-701…705 (machine room, pump room, process
chillers, roof): warning at 25 ppm, alarm at 150 ppm with emergency
ventilation EF-780, ESD at 300 ppm (compressors and ammonia pumps stop,
latched until reset). Each day has two small seal leaks (warning), one
chiller-area leak (alarm and ventilation) and one machine-room release that
trips the ESD.

**Recipes.** Four products (whole milk, chocolate milk, strawberry milk,
fruit juice drink: flow, holding temperature, legal limit, holding time,
dosing amounts) and two CIP program sets (standard daily, intensive weekly:
temperature, concentration and hold per phase and object type). Both move the
simulation, including the hold times: a longer hold lengthens the simulated
phase and the idle time after the run shrinks, so the schedule keeps its
length.

**Integrator reports.** CIP run record PDF per run (result, checks, sign-off
lines for operator and QA), the daily CIP summary and the divert log (batch
reports filtered by kind), mixing batches, and two production lines: the
process line (received, pasteurised, diverted, filled, diverts) and the
ammonia refrigeration daily report (run hours and starts per compressor,
electricity, cooling delivered, COP, saturated temperatures, HP cutouts,
ammonia warnings, alarms and ESD trips, time above 25 ppm).
`agg: count_above` counts the times a value rose above `limit`, and
`scale` also applies to `time_above`/`time_below` (`scale: 0.016667` gives
hours).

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
used while a tag has no value. An expression may also name a tag of the
simulated device itself (a saturation temperature computed from its
pressure); expressions have `log10`, `ln`, `exp`, `pow`, `min` and `max`
besides `sqrt`, `abs`, `round`, `clamp`, `avg` and `if`. A `count` wave with
`marks` (offsets in its period) moves on at each mark, for several runs a
cycle. The values are read on every poll, so loading
a recipe or typing a setpoint moves the simulated plant at once. Bind levels,
temperatures and rates rather than durations: a waveform runs on the wall
clock, so a new duration jumps the program to another point of its cycle.

## 3D layouts

Each generator ends with the template's 3D screen, written with the helpers in
`templates/tools/scene3d.py` (`Scene3D.area`, `.model`, `.pipe`, `.kpi`), and
links its 2D screens to their areas (`link_2d`, the header's *3D view ›*
button). Positions are metres on the plant floor (x east, y south); the
format is in [scene-3d.md](scene-3d.md).

| Template | 3D screen | Areas |
|---|---|---|
| `dry-fractionation` | `frac_3d` | feed tank, crystallisers, filter presses, olein & stearin, utilities |
| `physical-refinery` | `refinery_3d` | crude, degumming, bleaching, filtration, deodoriser, vacuum system, RBD oil storage, utilities |
| `liquid-food` | `food_3d` | receiving & silos, mixing, pasteuriser, buffer & filling, CIP station, ammonia refrigeration, utilities |

## Making a template

Templates live in `templates/<id>/project.yaml`, generated by a script in
`templates/tools/` (edit the script, run it, commit both), and are registered
in `src/project_templates.rs`. Names, tag lists, screens and figures must be
our own: never copy them from a customer project. The unit tests check that
every template imports cleanly, that its simulation covers every register,
that its bindings name its own tags, and that its batch and production
definitions (and checks) point at its own tags.
