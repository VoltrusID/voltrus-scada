# 3D screens

A 3D screen is a plant layout that an operator or a buyer can orbit. It stays
live: vessels fill to their levels, running, stopped and tripped equipment
take their state colours, pipes show flow while they carry product, labels
show live values, and equipment in alarm pulses. A click on a piece of
equipment opens the same faceplate popup as its 2D drawing. Each area of the
plant is a camera preset with a link to its 2D screen, and the 2D screens
link back to their place in 3D.

3D screens are part of the free core, in every edition. The three
[industry templates](templates.md) each ship one.

## Opening one

* From the screen tabs: a 3D screen is a normal screen (tab *3D plant* in the
  templates).
* From a 2D screen: the toolbar's **3D** button, when the 2D screen links to a
  3D screen (`scene3d` below), opens the 3D screen at that screen's area. The
  templates also have a *3D view ›* button in their header (an `open` action
  with `area`).
* By URL: `/?screen=<3d screen id>&view=twin&area=<area id>`.

In the 3D view:

* drag to orbit, right-drag or two fingers to pan, scroll to zoom; the camera
  eases smoothly to a preset;
* the buttons on the left fly to the whole plant or one area; **2D** opens the
  area's 2D screen;
* **Value labels** shows or hides the labels (small equipment shows its label
  only from close by), **Auto orbit** turns the camera slowly round the plant
  (for a wall screen or a showcase);
* labels never cover each other or the panels over the view: where equipment
  stands close, a label moves to the nearest free spot (above first) with a
  thin leader line to its equipment. Labels in alarm get the best spots, then
  the nearest. A label with no room at that zoom is hidden until you hover
  or click its equipment (the **Value labels** button counts them: *3 on
  hover*); zoom in to see them all;
* **Copy camera** (configure permission) copies the current camera as
  `{"pos": [...], "target": [...]}` for an area's camera in the layout file.

A browser without WebGL2 shows the same plant as live cards per area: the
values stay live, a click opens the faceplate, and each area links to its 2D
screen.

## The layout format

A 3D screen is stored like any other screen, as rows of its layout, so it is
versioned, published, diffed, exported, imported and renamed with the rest of
the project. Its settings row says `view: 3d`; every other row is one thing in
the scene, in **metres** on the plant floor: `x` east, `y` south (the camera
looks north), height up.

```yaml
screens:
- id: plant_3d
  name: 3D plant
  scada:
    equipment:
    - {equipment_id: __screen, equipment_type: screen, x: 0, y: 0, width: 1920, height: 1080,
       config: {kind: replace, view: 3d, title: 'Line 1 · 3D', screen: overview,
                camera: {pos: [12, 24, 36], target: [10, 1, 0]}}}
    - {equipment_id: tanks, equipment_type: area3d, x: 0, y: -2, width: 20, height: 10,
       config: {title: Tank farm, subtitle: 'TK-101, TK-102', screen: tank_farm,
                camera: {pos: [6, 12, 16], target: [0, 3, -2]}}}
    - equipment_id: tk101
      equipment_type: model3d
      x: -4          # centre of the footprint, east (m)
      y: -3          # centre of the footprint, south (m)
      width: 5       # footprint along x (m)
      height: 5      # footprint along y (m)
      sensors: [plant/tk101_lt, plant/tk101_tt]   # its tags: any of them in alarm marks it
      config:
        model: tank
        h: 7.5
        label: TK-101
        format: '%.0f %%'
        format2: '%.1f °C'
        color: '#c9ab5a'
        bindings:
          level: {kind: tag, tag: plant/tk101_lt}
          value: {kind: tag, tag: plant/tk101_lt}
          value2: {kind: tag, tag: plant/tk101_tt}
        actions:
        - {do: open, screen: tk101_faceplate, as: popup}
    - equipment_id: feed_line
      equipment_type: pipe3d
      x: 0
      y: 0
      width: 1
      height: 1
      config:
        points: [[-1.5, 0.6, -3], [3, 0.6, -3], [3, 0.6, 1]]   # [x, height, y] in m
        size: 0.15
        color: '#c9ab5a'
        bindings: {flow: {kind: expr, expr: '{plant/p101_run} > 0'}}
    - {equipment_id: k_flow, equipment_type: kpi3d, x: 0, y: 0, width: 1, height: 1,
       config: {label: Feed, unit: t/h, format: '%.1f', bindings: {value: {kind: tag, tag: plant/fic101_pv}}}}
```

Bindings (`config.bindings`) and actions (`config.actions`) are the same as on
2D parts ([screen-format.md](screen-format.md)): a tag, an expression or a
map per property, and click actions that open screens, write values or run
scripts. A tag rename rewrites them.

### Settings row (`__screen`)

| Key | Meaning |
|---|---|
| `view` | `3d` makes the screen a 3D screen (`2d`, the default, is a 2D screen) |
| `title` | shown over the scene (default: the screen's name) |
| `camera` | the whole-plant view, `{pos: [x, height, y], target: [x, height, y]}`; default: framed from the south |
| `screen` | the 2D screen of the whole plant (its **2D** button) |
| `labelRange` | value labels show within this many metres of the camera (default: from the plant size) |

`width` and `height` stay the 1920 × 1080 stage that popups open on.

A **2D** screen links to its place in a 3D screen with `scene3d` on its own
settings row: `scene3d: {screen: plant_3d, area: tanks}`. Its toolbar's 3D
button then opens the 3D screen at that area. An `open` action can name an
area too: `{do: open, screen: plant_3d, as: replace, area: tanks}`.

### `model3d`: equipment

`width` and `height` are the footprint along x and y (the model's own length
and depth before `rot`).

| Key | Meaning |
|---|---|
| `model` | `tank`, `crystalliser`, `vessel_h`, `silo`, `column`, `filter_press`, `leaf_filter`, `heat_exchanger`, `plate_exchanger`, `pump`, `compressor`, `condenser`, `cooling_tower`, `boiler`, `filler`, `cabinet`, `box` |
| `h` | height (m); default from the model and its footprint |
| `elev` | base elevation (m): on a platform or a rack |
| `rot` | turn about the vertical axis (degrees, anticlockwise seen from above) |
| `label` | tag name over the model |
| `bottom` | vertical vessels: `flat`, `dish` or `cone` |
| `agitator`, `jacket`, `legs` | vertical vessels: an agitator (turns while running), cooling jacket bands, legs |
| `count` | plates of a filter press or a plate exchanger, fans of a condenser or cooling tower |
| `lamp` | `false`: no status lamp on a horizontal vessel |
| `format`, `format2` | formats of `value` and `value2` (as text parts: `%.1f °C`) |
| `labelRange` | this label shows only within this many metres of the camera |
| `color` | product colour of the contents (level fill, containers on a filler) |

Live properties, usually bound:

| Property | Meaning |
|---|---|
| `level` | 0-100: the contents fill a see-through vessel to that height |
| `state` | `running`, `stopped`, `fault`, `idle` or `stale`: motor and lamp colour; rotating parts turn while `running`; `fault` pulses. A bound state whose tags have no value yet is `stale` |
| `alarm` | `crit` or `warn`; without it, the worst alarm of the row's `sensors` |
| `value`, `value2` | label lines: numbers through `format` / `format2`, or text |
| `open` | 0-1: filter press plates pulled apart (cake discharge) |
| `color` | contents colour (for example paler slurry as crystals form) |
| `visible` | `false` hides the model |

Equipment in alarm (or tripped) gets a pulsing ring on the floor and an
alarm-coloured label; critical ones blink.

### `pipe3d`: pipe runs

| Key | Meaning |
|---|---|
| `points` | `[[x, height, y], ...]`, 2 to 64 points; corners are bent |
| `size` | outer diameter (m), default 0.15 |
| `color` | colour of the fluid (the moving dashes); bindable, so a CIP line can show caustic, acid or water by phase |
| `flow` | `true` or a binding: the dashes move while it is true |

Pipes are grey steel; only flow shows colour (ISA-101: colour for meaning).

### `area3d`: areas and camera presets

`x`, `y`, `width`, `height`: the floor pad (centre and size, m).

| Key | Meaning |
|---|---|
| `title`, `subtitle` | painted on the floor, and the preset button's name |
| `camera` | `{pos, target}` of the preset; default: framed from the south |
| `screen` | the area's 2D screen (its **2D** button) |

### `kpi3d`: key figures

`label`, `unit`, `format` and a bound `value`: a tile over the scene (the
first five).

## Checks

Saving and importing check the 3D rows like 2D parts: an unknown `model` or
`bottom`, numbers that are not numbers, pipes with fewer than 2 or more than
64 points or points that are not `[x, height, y]`, cameras that are not
`{pos, target}`, an unknown `view`, a `scene3d` link without a screen.
Import warns about unknown screens an area, a settings row or a `scene3d`
link names.

## Making a layout

For v1 a 3D layout is written as a file, not drawn in an editor: the
templates generate theirs with `templates/tools/scene3d.py` (see the end of
each template's generator). Put the layout in the project file and import it
(`POST /api/v1/project/import`, or System › Project). Place equipment from the
2D screen's order and the plant drawing; keep footprints to scale. Use **Copy
camera** in the running view to get the camera of an area preset.

A converter (for example the InTouch import) can write the same rows: one
`model3d` per equipment symbol, `pipe3d` for its lines, one `area3d` per 2D
screen with `screen` set, and `scene3d` on the 2D screens.

## Performance

The scene is built from a few procedural shapes per piece of equipment with
shared materials; shadows are redrawn every two seconds, not every frame;
the pixel ratio drops to 1 when the frame rate falls. The three templates (20
to 41 pieces of equipment, 28 to 32 pipe runs) run at 57-60 fps in Chromium on
an AMD Ryzen laptop with integrated Radeon graphics at 1600 × 900.

For scripts and tests, `window.__voltrusScene3d.screenPos(id)` gives where a
piece of equipment is on the page, and `window.__voltrusScene3dLabels()` lists
the value labels with their offset from the equipment and whether each is
shown.

## Not yet

* No 3D editor: layouts are files (above). The Designer and the 2D edit mode
  do not edit 3D screens.
* The native operator console does not draw 3D screens; use the web client.
* No imported 3D models (glTF): equipment is procedural, in one style.
