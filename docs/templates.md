# Industry templates

An industry template is a whole Voltrus project for one kind of plant: a
device, tags with units and ranges, alarms with operator actions, history,
screens and popups drawn from [screen parts](screen-format.md), recipes, and
the batch definitions the Integrator reports read. It runs on a simulated PLC,
so a new user sees a working plant before connecting anything, and an
integrator starts a real job from it instead of from an empty screen.

Templates are free in every edition. The per-batch and daily PDF reports that
read them are part of the Integrator edition (Enterprise add-on), like the
other PDF reports.

| Template | id | What is in it |
|---|---|---|
| Edible-oil dry fractionation | `dry-fractionation` | feed/melt tank TK-101, six batch crystallisers CR-101…106, three membrane filter presses FP-201A/B/C, olein and stearin tanks TK-301/TK-302, utilities (cooling tower, chiller, hot water, compressed air, plant meter) |

Planned next: edible-oil physical refinery, then CIP with ammonia
refrigeration.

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
IV 64 second stage.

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
minutes instead of hours. Recipe values are real-plant values; the simulation
follows its fixed program and does not read them, and operator commands
(mode, hold) are stored but do not stop the simulated sequence.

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
Any project can use the same keys on its own step tags. They are plain
`source_config` keys: a tag rename does not rewrite the refs inside them.

## Making a template

Templates live in `templates/<id>/project.yaml`, generated by a script in
`templates/tools/` (edit the script, run it, commit both), and are registered
in `src/project_templates.rs`. Names, tag lists, screens and figures must be
our own: never copy them from a customer project. The unit tests check that
every template imports cleanly, that its simulation covers every register and
that its batch definitions point at its own tags.
