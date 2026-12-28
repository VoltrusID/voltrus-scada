# Values on screens

How the web client shows live values on dashboards (grid and canvas) and on 2D
SCADA screens: state colours, the trend popup and tag-swap faceplates.

## State colours

Every value bound to a tag shows its alarm state and its data quality, the same
way on every surface and with no setting per widget. One style map in the client
(`client/src/valueStyle.ts`) decides it:

| State | When | Colour (theme variable) | Marker | Label |
|---|---|---|:-:|---|
| Critical | the value is past a critical limit (high or low) | `--crit` | `!` | CRITICAL |
| Warning | the value is past a warning limit | `--warn` | `!` | WARNING |
| Bad | quality `bad`, `bad_comm_failure`, `bad_device_error`, `bad_config_error` | `--hmi-stale` | `✕` | BAD |
| Uncertain | quality `uncertain`, `uncertain_stale` | `--hmi-stale` | `?` | UNCERTAIN |
| Offline | the device is unreachable and there is no value | `--text-muted` | | OFFLINE |
| No data | quality `bad_no_value`: not read since the server started, and the device is not known to be offline | `--text-muted` | | NO DATA |
| Normal | none of the above | the widget's own colour | | |

Quality wins over the alarm level, because the server evaluates alarms on good
values only (a stale value past a limit is shown as uncertain, not as an alarm).
The live stream spells the status `crit`/`warn` and the REST snapshot
`critical`/`warning`; both map to the same state.

Where it shows:

* **Dashboard cards:** the value text, the status dot and badge, and the card
  border take the state colour; a bad or uncertain value gets its marker.
* **2D SCADA screens:** at runtime every bound widget except areas, labels and
  pipes gets a frame in the state colour (dashed for uncertain and offline) and a
  round marker badge at its top-right corner, with the state in the tooltip. The
  big number, indicator and data table widgets also colour the value and show the
  label. Equipment symbols keep their own run/stop/fault colours inside the frame.
* **Faceplates** (below) colour analog values the same way.

Colour is never the only cue: each state has a marker and a label for screen
readers. Both themes define every colour, and a client test checks that each
reaches 4.5:1 contrast on the background and on cards (`tests/contrast.test.ts`).

Limits: add-on widgets drawn by an edition (not the core widgets) decide their own
look; the 3D twin does not use the map.

## Trend popup

Clicking a live value opens a trend of that tag in a popup:

* on a dashboard card, the value itself (the rest of the card still opens the
  tag's detail page);
* on a 2D SCADA screen at runtime, any bound widget that has no faceplate and is
  not an operator control (sliders, toggles, number inputs and push buttons keep
  their own clicks), and every analog value inside a faceplate;
* in the tag list (Data Manager › Tags), the **trend** button of a row.

The popup shows 15 minutes, 1, 8 or 24 hours of history
(`GET /api/v1/history?sensor=<keys>&keyed_by=id`, refreshed every 10 s). **+ Add
pen** adds any other tag, up to six; clicking another value while the popup is open
also adds it. Each pen has its own y axis, drawn in the pen's colour at the left,
autoscaled to that pen's data with an 8 % margin, so a 0-5 bar pressure and a
1000-2000 m³/h flow are both readable on one chart. A flat line is centred, and a
digital pen (only 0 and 1) is drawn on a fixed 0-1 axis. The legend shows each
pen's last value and axis range and removes a pen with ×. Esc or a click outside
closes the popup.

Limits: the popup does not zoom or pan and shows the history resolution the
server returns for the range; the full detail chart (zoom, min/max band, export)
stays on the tag's detail page.

## Tag-swap faceplates

A faceplate is the popup an operator opens by clicking equipment on a 2D SCADA
screen. Without further setup a symbol opens the built-in faceplate for its one
bound tag (state, value against its limits, trend, start/stop). A **faceplate
definition** describes the popup for an equipment kind once, with named roles; each
symbol only stores which of its tags fills which role. Three pumps are one
definition and three short mappings.

A definition (`GET`/`POST /api/v1/faceplates`, `GET`/`PUT`/`DELETE /api/v1/faceplates/{id}`):

```json
{"id": "pump", "name": "Pump", "kind": "pump",
 "roles": [
   {"role": "run",   "label": "Running",      "kind": "state",   "required": true},
   {"role": "fault", "label": "Fault",        "kind": "fault"},
   {"role": "cmd",   "label": "Start / stop", "kind": "command"},
   {"role": "speed", "label": "Speed",        "kind": "analog"}]}
```

| Field | Values |
|---|---|
| `id` | 1-64 lowercase letters, digits, `_`, `-` |
| `kind` | `pump`, `motor`, `valve` (OPEN/CLOSE instead of START/STOP), `analog` |
| `roles[].kind` | `state` (on/off feedback), `fault` (on = tripped, blinks), `analog` (value in the state colours; click for the trend), `command` (writes 1 or 0 after an arm-and-confirm step), `setpoint` (the operator types a value) |
| `roles[].required` | the editor warns while an instance leaves it unmapped |

Unknown fields and values outside these lists are refused with `400` naming the
field. A definition that symbols still use cannot be deleted (`409` lists them);
`GET /api/v1/faceplates/{id}` returns them as `used_by`. Changing a definition
(new role, other label) changes the popup of every symbol that uses it.

An instance is a symbol whose config carries the definition id and a role map of
tag ids:

```json
{"symbol": "pump", "faceplate": "pump", "faceplateMap": {"run": 41, "fault": 42, "cmd": 43}}
```

**In the editor:** select a symbol, then in the inspector's *Faceplate* section
pick a definition and a tag for each role. If none exists yet, *+ Pump*, *+ Valve*
and *+ Analog measurement* save a starting definition. An unbound symbol takes
the first state or analog tag mapped as the tag it draws. **At runtime** clicking
the symbol opens the definition with that symbol's tags. Commands and setpoints go
through the command queue and write policy like every other write, and need the
operate permission.

**In a project file** definitions are the `faceplates` section, and a symbol's
`config.faceplateMap` names tags by `ref` (`device/key`), like its `sensors`
([project-format.md](project-format.md)).

Limits: one definition has no graphics of its own (the symbol draws the equipment);
roles are single tags (no arrays or nested equipment); MCP has no faceplate tools
yet (an agent writes definitions and mappings through a project import).

## Property bindings and the Designer

Screens can also be edited in the **Voltrus Designer** (beta; the 2D view's
**Designer** button, or `/designer?screen=<id>`), described in
[designer.md](designer.md). It saves the same rows as the 2D view's Edit mode,
which stays available.

The Designer can bind any property of a widget to a tag, an expression or a
value map (`config.bindings`, tags named by project ref `device/key`). At runtime
the 2D view evaluates them in the browser on every live update: a bound label
shows the expression's text, a bound `visible` hides the widget, a bound colour
follows the map. A binding that has no value yet (unknown tag, no reading) leaves
the property at its fixed value. The state colours above still apply on top.

## Drawing parts, popups and click actions

Screens can also be drawn from free parts (shapes, styled text, images),
open other screens as overlays or popups, act on clicks (open screens, write
values, enter numbers, run scripts) and animate any part from tags (colours,
blink, visibility, percent fill, moving, sizing, rotating, sliders). The
stored format, which importers and converters write, is
[screen-format.md](screen-format.md); the Designer side is in
[designer.md](designer.md#screen-parts-popups-actions-and-animation-built-v0680).
