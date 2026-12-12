# Import from InTouch

Voltrus SCADA imports the tag database of an AVEVA InTouch application: devices,
tags with their units, ranges and scaling, alarms and history settings, plus one
generated screen per tag group so values are live on the first day. It is free
and part of the core server.

The import reads only text files you export or already have:

* the **DBDump CSV** that WindowMaker writes (File > DBDump, or the
  `DBDump` utility). Both the plain and the spreadsheet-edited form are read:
  extra empty columns, short rows, any letter case in Yes/No values, UTF-8,
  UTF-16 or a Windows code page;
* optionally the application's **`dde.cfg`**, the plain-text list of access
  names, for a DBDump without an `:IOAccess` section.

It does not open windows (`.win`), the tag database file (`tagname.x`) or any
other binary file, and it needs no InTouch software. Windows, scripts, history
data, security and recipes are not part of this version: screens are rebuilt in
Voltrus, and the migration report lists what was left out.

Nothing is written until you confirm: the import produces a project file in the
[project format](project-format.md) and a dry-run plan first.

## In the web client

Menu > **InTouch Import** (administrators):

1. Upload the DBDump CSV and, if you have it, `dde.cfg`. Pick the alarm priority
   threshold, whether to keep write access and whether to import memory tags.
2. **Preview** shows the counts, the devices to be created, every skipped tag
   and every tag to review, grouped by reason, and what the import would create
   or update. The DBDump does not hold PLC addresses: type each device's IP
   address (rack and slot for S7, unit id for Modbus, the endpoint URL for OPC)
   and refresh the preview. A device left without an address is created
   disabled.
3. **Download report** saves the migration report (Markdown) for the
   commissioning file; **Download project** saves the YAML.
4. **Import** applies the project (merge: nothing that already exists and is not
   in the file is touched). A configuration snapshot is taken first.

S7 and OPC UA devices start polling after the next server restart. Then open the
generated **Imported: ...** screens.

## From the command line

```
voltrus import intouch DB.CSV --access dde.cfg \
    --device PLC1=10.0.0.10,rack=0,slot=1 \
    --device METER=10.0.0.20:502,unit=3 \
    -o plant.yaml
voltrus project import plant.yaml --dry-run
voltrus project import plant.yaml
```

`voltrus import intouch` writes the project file and a report next to it
(`plant-report.md`; `--report report.json` writes JSON) and prints the counts.
`--plan` also prints the dry-run plan against the server's database
(`--config` to choose it). Other options: `--critical-max N`,
`--keep-write-access`, `--no-memory-tags`, `--screen-max-tags N`
(`voltrus import intouch --help`).

Over HTTP: `POST /api/v1/import/intouch` (admin, multipart fields `dbdump`,
optional `dde_cfg` and `options` as JSON) answers `{project_yaml, report,
report_markdown, plan}` and writes nothing; apply `project_yaml` with
`POST /api/v1/project/import`.

## What is mapped

| InTouch | Voltrus |
|---|---|
| Access name on the S7 DAServer or SIDirect (`DASSIDirect`, with or without `\\node\`) | `s7_devices`, named after the access name |
| Access name on the Modbus TCP DAServer (`DASMBTCP`) | `modbus_devices` |
| Access name on an OPC or OPC UA gateway (FSGateway, OI Gateway, ...) | `opcua_devices`; items kept as node ids `ns=2;s=<item>` to check |
| Access name on Galaxy (`\\NA\NA`, MX), `VIEW` (another InTouch node), `HistData` | skipped, listed in the report |
| I/O tag (`IODisc`, `IOInt`, `IOReal`) | a tag on its device: bool, integer or real |
| Memory tag (`MemoryDisc/Int/Real`) | an internal tag (`source_type: internal`) |
| Message tags, indirect tags, group variables, history trend and tag ID tags | skipped, listed |
| Tag name | `key`: lower case, characters other than `a-z 0-9 _` replaced by `_`; a key that changed more than its case is listed |
| `Comment` | the tag's display name (the tag name when empty); the original name stays in `source_config.intouch_tag` |
| `Group` (other than `$System`) | `path`, and the screen grouping |
| `EngUnits`, `MinEU`/`MaxEU` (memory: `MinValue`/`MaxValue`) | `unit`, `min`/`max` |
| `MinRaw`/`MaxRaw` with `Conversion` Linear | S7: [linear scaling](#scaling) with clamp; Modbus: the register `scale` when the mapping has no offset |
| `Conversion` SquareRoot | imported unscaled, listed |
| `Logged` Yes, `LogDeadband` | historised, `history_deadband` (0 stores every change) |
| `Logged` No | `history_enabled: false`: live only, nothing stored ([historian](historian.md)) |
| `ReadOnly` No | writable only with *keep write access* (min/max from the EU range); otherwise read-only, counted in the report |
| Discrete alarm `AlarmState` On / Off | alarm at 1 (`crit` or `warn`) / at 0 (`low_crit` or `low_warn`) |
| `HiHi`/`Hi`, `LoLo`/`Lo` limits | `crit`/`warn`, `low_crit`/`low_warn` |
| `AlarmPri` | 1 to 100 critical, above 100 warning (changeable); two levels on one side that land on the same severity keep their order, the outer one critical |
| `AlarmValueDeadband` | `alarm.deadband` |
| `AlarmComment` | `alarm.action` (the operator response) |
| Deviation and rate-of-change alarms, alarm disable and inhibitor tags | not imported, listed |
| `InitialValue` of memory tags | not imported (internal tags start without a value), listed |

S7 items read: `DBn,X<byte>.<bit>`, `DBn,B|BYTE`, `W|WORD`, `INT`, `D|DWORD`,
`DINT`, `REAL` with a byte offset, and the marker, input and output areas
(`M10.2`, `MW20`, `MREAL4`, `I0.1`, `IW64`, `Q4.0`, German `E`/`A` too). Strings,
dates and other suffixes are skipped and listed. Modbus items read: 5- and 6-digit
references (`40001`, `400001`, `30001`, `00001`, `10001`) with an optional `F`
(float), `L` (32-bit signed), `U` (32-bit unsigned) or `I`/`S` (16-bit signed)
suffix; a bit inside a register (`40001:3`) is skipped.

Each generated screen holds the tags of one InTouch group, or, when the
application only uses the root group, of one access name and data block
(`PLC1 DB10`), split into pages of 150 tags.

## The migration report

Every tag ends up in one of three places: imported, **skipped** (with the
reason and the item or access name) or imported with something **to review**
(a renamed key, scaling left out, an alarm part not imported, a device without
an address, ...). The report lists the counts per reason and every tag, so it
doubles as the checklist of what to finish by hand.

## Scaling

S7 tags can carry a linear raw-to-engineering scaling, for analog values the
PLC delivers raw (an analog input read as 0 to 27648):

```yaml
s7_devices:
- name: PLC1
  url: 10.0.0.10:102
  tags:
  - name: tt_101
    tag_address: DB20.DBW0
    data_type: int
    scaling: {raw_min: 0, raw_max: 27648, eng_min: 0, eng_max: 150, clamp: true}
```

A read is converted before it reaches the cache, so alarms, history, screens and
the tag API all see engineering units. A write is converted back to the raw
value, then encoded in the tag's data type. With `clamp`, a reading outside the
raw range is held at the nearest engineering limit (as InTouch does) and a write
outside the engineering range is refused. Booleans are never scaled. The same
field is accepted by `POST /api/v1/s7/devices/{id}/tags`.
