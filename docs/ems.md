# Voltrus SCADA as an EMS: energy per work order

Status: phase 1 is built in the Enterprise add-on (Integrator tier):
VoltrusID/voltrus-scada-enterprise PR #24, with the operator and API
reference in that repository's `docs/enterprise/energy-per-order.md`. This
note covers what exists, the design, the tier split, and copy for the site.

## Why

Plants that run work orders want energy reported per order, per batch and per
unit (kWh per good unit). They ask for it for cost accounting, for ESG
reporting and for product-level benchmarks. Most SCADA and EMS tools stop at
kWh per meter per day: getting to per-order numbers usually means custom
scripts that join an MES export with a historian query, by hand, every month.
One MES project we know of asked for exactly this, and its integrator could not
deliver it with the tools on hand.

## What existed before

| Area | Where | What |
| --- | --- | --- |
| Meter drivers and templates | Core | Modbus TCP and the other protocols; a built-in Schneider PM5560 template. Its energy registers are INT64, which the Modbus driver does not read yet, so map float32/float64 registers or combine registers with an expression tag (see the Enterprise `docs/enterprise/energy.md`). |
| Historian | Core | Raw samples, compression, hourly and daily tiers ([historian.md](historian.md), [retention.md](retention.md)). Trends, CSV and Excel export of any kW or kWh tag. |
| Dashboards | Core | Live and trend widgets on any meter tag. |
| OEE and downtime | Core | Machine state from a tag; no work-order context. |
| PLN bill shadow | Enterprise add-on, Integrator | Sites, PLN I-3/I-4 tariffs, hourly kWh/kVArh from cumulative counters (rollover, resets, gap quality), LWBP/WBP bands, shadow bill, month-end projection, power factor and peak-hour alarms. |
| Scheduled PDF reports | Enterprise add-on, Integrator | Tag statistics and alarms, by email. |

What was missing: any notion of a work order, allocation of energy to one, and
tariffs outside PLN.

## Work-order context model (source agnostic)

A work order is `{order number, product, line, running segments, good, reject}`.
Every source is turned into **events** (start, pause, resume, end, quantity,
absolute quantities). Each event is stored once under a key and the order is
folded again from all of them, sorted by time. A retry, a late event or events
in the wrong order give the same order. An order runs while at least one of its
stations runs. The line's output is the last routing step (the highest
operation sequence), so a multi-station line is not double counted.

| Source | Phase 1 |
| --- | --- |
| (a) Voltrus MES | Yes. The MES emits `production.event` for every shop-floor log row (voltrus-mes PR #4) on its signed webhook bus. SCADA verifies the timestamped HMAC and maps lines by MES line or station code. The MES production report CSV is also accepted as is. |
| (b) PLC tags | Yes. An order number tag and a running bit per line, with optional cumulative good/reject counters and a product number tag. Good-quality readings only; the state survives a restart. |
| (c) REST API | Yes. Events or whole records, with an integration API key; retries are idempotent by `event_id`. MQTT goes through a flow to the REST API for now. |
| (d) Operator entry on the HMI | Yes, in the web client's "Line control" tab (operator role). No HMI screen widget yet. |
| (e) CSV import | Yes. Order records or the MES report; re-import corrects. |

## Energy allocation model

* Meters are cumulative kWh counters in the historian, mapped to lines. A line
  can have several meters (added up), and a meter can feed several lines (a
  shared meter, such as compressed air or chilled water).
* The range is cut at every order event, tariff band edge and demand interval
  edge. Each slice's energy is the counter difference (linear between the
  samples around the cut).
* A slice's energy goes to the orders running on the meter's lines:
  * **runtime share** (default): equal shares among the orders running at that
    moment;
  * **quantity share**: in proportion to each running order's production rate;
  * **fixed shares**: per line, by a weight.
* Energy that no order takes is reported, never hidden:
  * **paused**: between segments of one order;
  * **changeover**: between orders less than the limit apart (60 min by
    default), credited to the next order but not added to its kWh;
  * **idle**: everything else.
* Conservation check: for every meter, orders + paused + changeover + idle
  equal what it counted. The report shows this check.

## Report contents

Per order:
* kWh, peak kW (highest average over a 15-minute demand interval while the
  order ran), runtime, good and reject, and kWh per good unit. With zero good
  units, kWh per unit is not defined and the order is flagged.
* Cost per tariff band, with time-of-use tariffs for any country: bands with
  local hours, optional weekdays, across midnight. Presets: PLN I-3
  (LWBP/WBP), a peak/shoulder/off-peak example and a flat rate. The time zone
  is a fixed offset; no daylight saving or holidays yet.
* CO2 from a configurable grid emission factor.
* Comparison with the product's baseline: a configured kWh per unit, or the
  best clean order of the product in the report.

Per line: kWh in orders, paused, changeover and idle (kWh and cost), CO2 of all
its energy, and kWh per unit over the range.

Formats: the web client, CSV, PDF, and JSON through the API.

## Integrity

* Every report is computed from the raw historian samples when it is
  requested. Nothing is cached, so corrections and late data flow through, and
  the same inputs always give the same numbers.
* Gaps are flagged, not silently interpolated:
  * Samples that stop for longer than the meter's limit make the order
    `estimated`. The kWh across the gap is the counter difference spread over
    the gap, and its size is shown.
  * No samples at all makes it `incomplete`. That energy is not counted and the
    minutes are shown.
  * Counter resets are flagged.
* Every write is audited.

## Tier split (existing tiers and prices, unchanged)

| | Core (free) | Integrator | Enterprise |
| --- | :-: | :-: | :-: |
| Meter drivers and templates, historian, kW/kWh trends and dashboards, CSV/Excel export | yes | yes | yes |
| PLN bill shadow, power factor and peak-hour alarms | | yes | yes |
| Energy per work order: MES, PLC, API, operator and CSV sources; allocation; TOU tariffs; per-order report with CSV and PDF; CO2 with a configured factor | | yes | yes |
| Proposed: daily kWh per meter as a ready-made Core view (today a trend or export) | proposed | | |
| Proposed: multi-site energy roll-up, ESG export formats, scheduled per-order reports, API at volume | | | proposed |

Why per-order energy is Integrator: it is what the integrator sells on top of
the SCADA, it is the existing energy tier, and it needs no new flag (the add-on
checks `tier != Community`, like the PLN bill). The multi-site hub itself stays
Integrator as today. Only a multi-site *energy* roll-up is proposed for
Enterprise.

## Phase 2 candidates

* An HMI widget for operator entry on SCADA screens.
* MQTT as a direct source.
* Scheduled per-order reports by email.
* Multi-site roll-up.
* ESG export (GHG Protocol scope 2, location based).
* Demand charges, holidays and daylight saving in tariffs.
* A Core daily-energy view.

## Demo

On an Integrator or Enterprise install (the live demo runs Enterprise), go to
**Insights › Energy per Order › Load the demo bottling plant**, or
`POST /api/v1/energy/orders/demo` with a configuration role. It creates an
invented plant:

* Line 3, PET bottling: still water, sparkling water, and iced tea (hot fill).
* Line 4, case packing.
* A compressed-air meter shared by both lines.
* The PLN I-3 tariff and an example emission factor.

It writes 8 days of one-minute meter samples and the orders of those days, then
keeps extending them every minute. Each week includes a 25-minute meter outage
and one batch rejected whole.

Things to show:
* an order across 18:00 (WBP), split into LWBP and WBP;
* the shared air meter split between lines;
* the changeover and idle rows;
* the gap flag and the zero-good batch;
* the CSV and PDF exports.

## Suggested site copy

Only what ships in phase 1. For the product page's energy section:

**Energy per work order**

Know what every order cost in energy. Voltrus SCADA reads your energy meters
and your work orders, and reports kWh, peak kW, cost and kWh per good unit for
each order.

- Orders from Voltrus MES, your PLC (order number and running bit), a REST API
  for any MES or ERP, operator entry, or a CSV file.
- Shared meters split by runtime or production share. Idle and changeover
  energy are shown on their own, never hidden in an order.
- Time-of-use tariffs for any country. PLN LWBP/WBP is built in.
- CO2 per order from your grid's emission factor.
- Compare each order with the product's baseline or its best run.
- Every number is recomputed from the raw meter data, and gaps are flagged,
  not filled in.
- Export to PDF or CSV, or read it through the API.

Included in the Integrator and Enterprise plans.

Indonesian:

**Energi per work order**

Ketahui biaya energi setiap order. Voltrus SCADA membaca meter energi dan work
order Anda, lalu melaporkan kWh, kW puncak, biaya dan kWh per unit bagus untuk
setiap order.

- Order dari Voltrus MES, PLC (nomor order dan bit running), REST API untuk MES
  atau ERP apa pun, input operator, atau file CSV.
- Meter bersama dibagi menurut waktu jalan atau porsi produksi. Energi idle
  dan changeover ditampilkan terpisah, tidak disembunyikan di dalam order.
- Tarif waktu penggunaan untuk negara mana pun. LWBP/WBP PLN sudah tersedia.
- CO2 per order dari faktor emisi jaringan listrik Anda.
- Bandingkan setiap order dengan baseline produk atau order terbaiknya.
- Semua angka dihitung ulang dari data mentah meter, dan celah data ditandai,
  tidak diisi.
- Ekspor ke PDF atau CSV, atau ambil lewat API.

Termasuk dalam paket Integrator dan Enterprise.

Do not claim: multi-site energy roll-up, ESG report formats, scheduled
per-order emails, MQTT ingestion, or demand charges. None of these ship yet.
