# Screen format: parts, popups, actions and animation

How a 2D screen is stored when it is drawn from free parts (shapes, text,
images), opens other screens, reacts to clicks and animates its parts. This is
the format the Designer saves and the format importers and converters write;
it is stable within `voltrus-project/1` (new optional keys may be added, the
meaning of the keys below does not change).

The general rules of a screen's rows (ids, `config.z` stacking, groups,
`config.bindings`) are in [designer.md](designer.md); this page adds what is
new since v0.68.0. Everything here goes through every write path alike:
`PUT /api/v1/screens/{id}/scada-layout` (and the per-table routes), MCP, live
collaboration, the version history, publishing and project files.

## Where it lives

A screen is a list of rows, `scada_equipment` in the database and
`screens[].scada.equipment[]` in a project file:

```yaml
screens:
- id: tank_area
  name: Tank area
  scada:
    equipment:
    - {equipment_id: __screen, equipment_type: screen, x: 0, y: 0, width: 1280, height: 720, config: {kind: replace}}
    - {equipment_id: t101, equipment_type: shape, x: 120, y: 140, width: 180, height: 300,
       config: {shape: round_rect, radius: 10, fill: '#2f6db5', fillBackground: '#e3e6ea', fillPercent: 100,
                bindings: {fillPercent: {kind: tag, tag: plant/t101_level}}}}
    - {equipment_id: t101_label, equipment_type: text, x: 120, y: 450, width: 180, height: 28,
       config: {text: T-101, value: '', format: '%.1f %%', align: center,
                bindings: {value: {kind: tag, tag: plant/t101_level}}}}
```

Row fields: `x`, `y`, `width`, `height` are stage pixels (the part's box),
`rotation` mirrors `config.rotation`, `config` holds everything else. A
part's own drawing is in its box's coordinates: (0, 0) is the box's top left.

## Screen settings

One optional row per screen: `equipment_type: screen`, `equipment_id:
__screen`. It is never drawn. A screen without it is a replace screen of
1920 × 1080, as every screen was before v0.68.0.

| Field | Meaning | Default |
|---|---|---|
| `width`, `height` | **design size**: the stage the parts are drawn on, 40-7680 px | 1920 × 1080 |
| `x`, `y` | where an overlay or popup opens, in the stage units of the screen it opens over | 0, 0 |
| `config.kind` | `replace` (fills the window), `overlay` (opens over the current screen), `popup` (opens on top of everything) | `replace` |
| `config.modal` | popup: a backdrop takes every click under it until it closes | `false` |
| `config.titleBar` | overlay and popup: a title bar with a close button | `true` |
| `config.title` | title bar text | the screen's name |
| `config.closeOnOutside` | popup that is not modal: a click outside closes it | `false` |
| `config.background` | stage colour (any CSS colour) | the theme's stage colour |
| `config.scale` | replace screen at runtime: `fit` (scaled to the window, aspect kept), `stretch` (fills the window), `none` (1:1, scrolls) | `fit` |

**Runtime.** A replace screen is the main screen; opening another replace
screen navigates to it and closes every overlay and popup. Overlays and
popups are not screen tabs: they open from parts' actions (`GET
/api/v1/screens` names each screen's `screen_kind`, from the published
settings row when there is one). The tabs list them in Edit mode, so they can
be designed. Overlays and popups
are drawn over the main screen's stage, in its units, so they scale with it;
the newest is on top. A popup's parts work like the main screen's (bindings,
actions, controls, trends); faceplates open from the main screen.

## Parts

Three `equipment_type`s draw free graphics. They take no tag of their own
(`sensor_bindings: []`); anything live comes from bindings. Every property
below can be fixed or bound (tag, expression or map; [designer.md](designer.md)).
Colours are CSS colours (`#rrggbb`, `rgb()`, `var(--hmi-stroke)`) or `none`.
Defaults follow the ISA-101 light stage: grey outlines and fills, colour kept
for abnormal states.

### `shape`

| Key | Values | Default |
|---|---|---|
| `shape` | `rect`, `round_rect`, `ellipse`, `line`, `polyline`, `polygon` | `rect` |
| `points` | `[[x, y], …]` in the part's pixels; `line` uses the first two, `polyline` at least 2, `polygon` at least 3 | — |
| `radius` | `round_rect` corner radius, px (`radiusY` for elliptic corners) | 8 |
| `stroke` | line colour; `none`: no outline | `var(--hmi-stroke)` |
| `strokeWidth` | px, 0 = no outline | 1 |
| `dash` | `solid`, `dash`, `dot`, `dash_dot`, `dash_dot_dot` (lengths in multiples of the width) | `solid` |
| `fill` | fill colour of closed shapes; `none`: hollow | `var(--hmi-body-mid)` |
| `fillPercent` | 0-100: how much of the inside is filled (level, progress) | 100 |
| `fillDirection` | where the fill starts: `up` (from the bottom), `down` (from the top), `right` (from the left), `left` (from the right) | `up` |
| `fillBackground` | colour of the unfilled part | `none` |
| `blinkFill`, `blinkStroke` | while `blink` is on, the fill or line alternates with this colour | — |
| `rotation` | degrees, around the box centre | 0 |

Closed outlines are drawn half a line width inside the box, so a rectangle's
box is its outer edge. Points are not inset. When the Designer resizes a point
shape, it scales the points with the box; a row written with both a new size
and new points keeps the points as written.

### `text`

| Key | Values | Default |
|---|---|---|
| `text` | the text (newlines allowed) | `Text` |
| `value` | when it has a value (normally bound), the part shows `format` applied to it instead of `text` | — |
| `format` | printf style: `%d`, `%.2f`, `%05.1f`, `%e`, `%g`, `%x`, `%o`, `%b`, `%s`, `%%`; flags `- + 0 #` and a space | `%s` |
| `fontFamily` | any CSS family (`Tahoma`, `Arial`, …); empty: the app font | — |
| `fontSize` | px | 16 |
| `fontWeight` | `normal`, `bold`, `100`-`900` | `normal` |
| `italic`, `underline` | booleans | `false` |
| `align` | `left`, `center`, `right` | `left` |
| `valign` | `top`, `middle`, `bottom` | `middle` |
| `wrap` | wrap at the box width | `false` |
| `color` | text colour | `var(--hmi-stroke)` |
| `background` | box colour | `none` |
| `blinkColor` | while `blink` is on, the text alternates with this colour | — |
| `rotation` | degrees | 0 |

Value display: bind `value` and set `format`, e.g. `value: {kind: tag, tag:
plant/flow}`, `format: '%.1f m³/h'`. On/off messages are a map binding on
`text` (`{kind: map, expr: '{plant/p1_run}', cases: [{op: '>=', v: 1, out:
RUNNING}], else: STOPPED}`). Expressions also have `format("%.1f", x)`.

### `image`

| Key | Values | Default |
|---|---|---|
| `image` | an image id from the image library, or an embedded `data:image/(png\|jpeg\|gif\|bmp\|webp);base64,…` URL | — |
| `fit` | `stretch` (to the box), `contain` (inside, aspect kept), `cover` (fills, aspect kept, cropped), `none` (original size, top left) | `stretch` |
| `smooth` | `false`: hard pixels when scaled (old bitmaps) | `true` |
| `rotation` | degrees | 0 |

Prefer library images: a screen's rows travel in one request of at most 1 MB,
and the same bitmap used 50 times is stored once.

### Images

The image library holds the bitmaps image parts show:

* `id` is the lowercase hex SHA-256 of the bytes, so the same picture uploaded
  or imported twice is one image (deduplication for converters is free);
* types: PNG, JPEG, GIF, BMP and WebP, read from the bytes (never SVG, which
  can carry script); at most 8 MB each.

| Route | Who | What |
|---|---|---|
| `GET /api/v1/images` | signed in | `{items: [{id, name, mime, size, width, height}]}` |
| `GET /api/v1/images/{id}` | signed in | the bytes, cached as immutable |
| `POST /api/v1/images?name=pump.png` | roles that configure | body: the bytes; answers `201` with the entry |
| `DELETE /api/v1/images/{id}` | roles that configure | `409` with `used_by` while a draft or published screen shows it |

In a project file, section `images` (before `screens`):

```yaml
images:
- id: 3f0c…e9          # SHA-256 of the bytes
  name: pump.png
  mime: image/png
  data: iVBORw0KGgo…    # base64
```

Import checks every entry (base64, the type from the bytes equals `mime`, the
id equals the hash) and that every `config.image` id is in the file or, on a
merge, in the database.

## Animation (every part)

These properties exist on every widget type, not only the new parts, and can
all be bound. Unbound, they keep the part as designed.

| Key | Meaning | Default |
|---|---|---|
| `visible` | `false`: not drawn (existing) | `true` |
| `opacity` | 0-1 (existing) | 1 |
| `blink` | blinks: hidden half of each period, or in its blink colours (shape, text) | `false` |
| `blinkSpeed` | `slow` (2 s period), `medium` (1 s), `fast` (0.5 s) | `medium` |
| `disabled` | its click actions, slider and controls do nothing | `false` |
| `offsetX`, `offsetY` | moves the part by this many px | 0 |
| `scaleX`, `scaleY` | size factor (1 = as designed, 0.5 = half) | 1 |
| `rotateBy` | turns the part by this many degrees, on top of `rotation` | 0 |
| `originX`, `originY` | the point size and rotation anchor on, as a fraction of the box (0 left/top, 0.5 centre, 1 right/bottom) | 0.5 |

Typical bindings:

| Animation | Binding |
|---|---|
| discrete fill colour | `fill: {kind: map, expr: '{p/run}', cases: [{op: '>=', v: 1, out: '#2f8f4e'}], else: '#9aa1a9'}` |
| analog colour thresholds | `fill: {kind: map, expr: '{p/temp}', cases: [{op: '>=', v: 90, out: '#d64545'}, {op: '>=', v: 75, out: '#e0a526'}], else: '#9aa1a9'}` |
| visibility | `visible: {kind: expr, expr: '{p/valve_open} == 0'}` |
| blink on fault | `blink: {kind: tag, tag: p/pump_fault}` with `blinkFill: '#d64545'` |
| disable by access | `disabled: {kind: expr, expr: '{p/local_mode} > 0'}` |
| level fill | `fillPercent: {kind: expr, expr: 'scale({p/level}, 0, 5, 0, 100)'}` |
| move along x | `offsetX: {kind: expr, expr: 'scale({p/carriage}, 0, 1000, 0, 400)'}` |
| bar height from the bottom | `scaleY: {kind: expr, expr: '{p/level} / 100'}`, `originY: 1` |
| rotation | `rotateBy: {kind: expr, expr: '{p/fan_angle}'}` |

## Actions

`config.actions`: what a click on the part does at runtime, run in order (at
most 16). Any widget can have them. Tags are refs (`device/key`), screens
ids, scripts names, so they survive export and import like bindings; a tag
rename rewrites them (internal tags too: their last value moves with the
key, and screens open in a browser or a live design session take the new
refs at once).

| `do` | Fields | Effect |
|---|---|---|
| `open` | `screen`, `as` (`auto`, `replace`, `overlay`, `popup`; default `auto`: the screen's own kind), `x`, `y` (optional: open there instead of the screen's own position) | opens the screen |
| `close` | `screen` (optional) | closes that overlay or popup; without `screen`, the one the part is in |
| `toggle` | as `open` | closes the screen when it is open, else opens it |
| `write` | `tag`, `mode`, `value`, `confirm` | `set` writes `value` (default 1), `reset` 0, `toggle` 0 or `value` depending on the tag's value, `value` writes `value`, `momentary` writes `value` (default 1) on press and 0 on release; `confirm: true` asks first |
| `input` | `tag`, `min`, `max`, `decimals`, `prompt` | asks the operator for a number within the limits and writes it |
| `script` | `script`, `prompt`, `maxLength`, `confirm` | runs the script as the operator; with `prompt`, the operator types a text first (at most `maxLength`, 1024) and the script gets it as `input.text` |

```yaml
config:
  label: Start P-101
  actions:
  - {do: write, tag: plant/p101_cmd, mode: set, confirm: true}
  - {do: close}
```

**Permissions.** Opening and closing screens is open to everyone who sees the
screen. Writes, number entry and scripts need the operate permission, and go
through the command queue, each tag's write policy (range, rate, reason) and
the edition's signature rules like every other write. A viewer's click shows
that their role cannot operate. A part with `disabled: true` does nothing.

**Scripts.** `POST /api/v1/screens/{id}/actions/run` with `{widget, action,
text?}` runs the script of `actions[action]` of that part, looked up in the
published screen (what operators see): only a script a screen's part names
can be run this way, and only as the part says (text only with a `prompt`,
within its length). The script gets `input = {screen, widget, user, text}`,
writes as `script:<name>` through the write policies, and its run is logged
in the script's executions (`trigger: screen`) and in the audit log. Operate
permission.

## Slider

`config.slider` makes a part draggable along one axis at runtime; its
position follows the tag and releasing it writes the value (operate
permission, write policy as above).

| Key | Meaning |
|---|---|
| `tag` | the tag ref it shows and writes |
| `axis` | `x` (horizontal) or `y` (vertical) |
| `min`, `max` | tag values at the start position and at the end |
| `travel` | px from start to end along the axis; negative: left or up |

```yaml
config: {slider: {tag: plant/fcv101_sp, axis: y, min: 0, max: 100, travel: -200}}
```

## 3D screens

A screen whose settings row has `view: 3d` is a 3D plant layout: its rows
(`model3d`, `pipe3d`, `area3d`, `kpi3d`) are equipment, pipes, areas and key
figures in metres, with the same bindings and actions as the parts above. A
2D screen links to its place in a 3D screen with `scene3d: {screen, area}` on
its settings row, and an `open` action may name an `area`. See
[scene-3d.md](scene-3d.md).

## Groups and stacking

Unchanged ([designer.md](designer.md)): rows are drawn in `config.z` order,
members of a group share `config.group` (flat), `config.locked` keeps a part
in place in the editor. A converter flattening nested groups can keep the
original path in a key of its own (unknown keys are kept).

## Checks

Saving a screen (`PUT …/scada-equipment`, `…/scada-layout`) and importing a
project refuse malformed parts with `400` naming each problem: an unknown
`shape`, `dash`, `kind`, action `do` or write `mode`, points that are not
`[x, y]` pairs or too few for the shape, a value write without a value, a
slider without a tag, an image that is neither a library id nor an allowed
data URL, a settings row with another id or a size outside 40-7680 px.
Project import also reports unknown tags in actions and sliders, unknown
scripts and images (errors) and unknown screens (warnings: the target may be
imported later).

## Not yet

* The native operator console and Studio draw shapes, text and their animation,
  and open and close screens from actions, popups included. They do not yet
  draw images or 3D screens (a note says so), run actions that write a tag or
  run a script, or move sliders; use the web client for those. A turned text
  part stays upright there, and fonts other than fixed-width ones are the
  app's own.
* Nested groups (flattened on import), gradients and arrowheads.
* Text entry into tags (tags hold numbers): use a script action with a
  `prompt`.
