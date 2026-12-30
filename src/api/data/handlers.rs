use super::*;

/// GET /api/data?screen=X — fetch data sources, generate values using generators
/// For source_type == "modbus": read from cache, evaluate expression if present
#[utoipa::path(
    get,
    path = "/api/v1/data",
    responses(
        (status = 200, body = Vec<DataSourceData>),
    ),
    tag = "Data",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn get_data(
    State(state): State<AppState>,
    Query(params): Query<DataQuery>,
) -> Result<impl IntoResponse, AppError> {
    let screen_id = params.screen.as_deref();
    let data_sources = state.storage.list_data_sources(screen_id).await?;
    let cache_data = state.cache.get_all().await;
    let now = crate::timeutil::now_secs() as f64;
    let result = evaluate::evaluate_data_sources(&data_sources, &cache_data, now);
    Ok(Json(result))
}

/// GET /api/history?range=30m&screen=X&sensor=key1,key2&agg=sampling
/// Every tag answers its stored samples, and nothing where none are stored. Only a tag
/// of a simulated source type (`random_walk`, `sine`, `step`, `sawtooth`, `constant`,
/// `noise`, `none`, `simulation`) that never had a stored sample has a generated history.
/// Once values were pushed for its device and stored, it answers those only, and nothing
/// for a range without any: generated and stored values are never mixed.
/// `sensor` (comma-separated tag keys) and `device` narrow the answer to those tags.
/// `agg` is `sampling` (default), `avg` or `minmax`: the last two bucket the series into
/// `interval` and `minmax` adds `min` and `max` arrays next to `values`.
///
/// Every series covers the whole requested window, up to its newest sample. A window
/// with more samples than a response carries is thinned evenly over its whole length,
/// never cut off: `sampling` answers every sample up to 2000 per tag and then the newest
/// sample of each of 2000 equal slices (`downsampled: true` is added to such a series);
/// `detail=full` does the same with a cap of 10000 points per tag. `avg` and `minmax` use
/// the range's `interval`, widened if that would exceed 10000 points. Tags that are
/// expressions are evaluated on the bucketed values of their inputs.
///
/// One answer holds at most `history.max_points` points (default 200000), all tags
/// together: with many tags each gets an equal share (`points_per_tag` in the answer),
/// thinned the same way. `points` asks for fewer per tag, e.g. the width of the chart in
/// pixels. A role can have stricter limits (`history.roles`): too many tags or too long
/// a window is answered 400 with a message, and too many queries of the role at once
/// 429; the server's own `history.max_concurrent` 503 (docs/historian.md, "Query limits").
/// `data` is keyed by tag key, and keys are not unique (two devices may share a register
/// name), so the later source overwrites the earlier one; `keyed_by=id` keys it by data
/// source id (the `id` of each `sensors` entry) instead, which is always unique.
/// Returns compact format: each sensor has {values: [f64], times: [unix_ms], start: unix_ms,
/// interval: ms, count: usize}. `times[i]` is when `values[i]` was taken (for `avg` and
/// `minmax`, the start of its bucket). Samples need not be evenly spaced: a stretch without
/// data has no points. `interval` is only their mean spacing, so use `times` to place a value,
/// not `start + i * interval`.
#[utoipa::path(
    get,
    path = "/api/v1/history",
    responses(
        (status = 200, body = HistoryResponse),
    ),
    tag = "Data",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn get_history(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Query(params): Query<DataQuery>,
) -> Result<impl IntoResponse, AppError> {
    history_answer(&state, &user.role, params, None).await
}

/// The answer of `GET /api/v1/history` for a user with `role`, within its
/// limits and within `budget` points when given (MCP `read_history`).
pub(crate) async fn history_answer(
    state: &AppState,
    role: &str,
    params: DataQuery,
    budget: Option<usize>,
) -> Result<Json<HistoryBody>, AppError> {
    let range_str = params.range.as_deref().unwrap_or("30m");
    let agg = params.agg.as_deref().unwrap_or("sampling");
    let screen_id = params.screen.as_deref();
    let keyed_by_id = params.keyed_by.as_deref() == Some("id");
    let data_sources = history::filter_sources(
        state.storage.list_data_sources(screen_id).await?,
        params.sensor.as_deref(),
        params.device.as_deref().or(params.device_id.as_deref()),
    );

    let loaded = load_limited(state, role, &data_sources, &params, budget).await?;
    let (start, interval_ms) = (loaded.window.0, loaded.interval_ms);

    let mut data_source_summaries: Vec<DataSourceSummary> = Vec::with_capacity(data_sources.len());
    let mut data = SeriesMap::new();
    for (data_source, tag) in data_sources.iter().zip(loaded.series) {
        let series_key = if keyed_by_id {
            data_source.id.to_string()
        } else {
            data_source.key.clone()
        };
        data_source_summaries.push(DataSourceSummary {
            id: data_source.id,
            key: data_source.key.clone(),
            name: data_source.name.clone(),
            unit: data_source.unit.clone(),
            color: data_source.color.clone(),
            warn_val: data_source.warn_val,
            crit_val: data_source.crit_val,
            decimals: data_source.decimals,
            source_type: data_source.source_type.clone(),
        });
        data.insert(
            series_key,
            CompactSeries::new(tag, agg == "minmax", start, interval_ms),
        );
    }

    // Serialized straight from the points: building a `serde_json::Value` of
    // every value first took about 30 bytes per number on top of the points and
    // the JSON text, so one trend of every tag over a day (93 MB of JSON with
    // `detail=full`) raised the process to 370 MB for a moment.
    Ok(Json(HistoryBody {
        sensors: data_source_summaries,
        data,
        range: range_str.to_string(),
        interval: interval_ms,
        points_per_tag: loaded.points_per_tag,
    }))
}

/// A history query's series, loaded within the limits of the user's role.
struct Loaded {
    series: Vec<history::TagSeries>,
    window: (i64, i64),
    interval_ms: u64,
    points_per_tag: usize,
}

/// Check a query of `sources` against the limits of `role` (and `budget`),
/// wait for a slot, and load it with each tag's share of the point budget.
async fn load_limited(
    state: &AppState,
    role: &str,
    sources: &[crate::models::DataSource],
    params: &DataQuery,
    budget: Option<usize>,
) -> Result<Loaded, AppError> {
    let range_str = params.range.as_deref().unwrap_or("30m");
    let detail = params.detail.as_deref();
    let window = generators::parse_range(range_str);
    let mut limits = state.history_guard.limits(role);
    if let Some(budget) = budget {
        limits = limits.with_budget(budget);
    }
    limits
        .check(role, sources.len(), window.1 - window.0)
        .map_err(AppError::bad_request)?;
    let points_per_tag = limits
        .points_per_tag(sources.len())
        .min(params.points.unwrap_or(usize::MAX).max(1));
    let _slot = state.history_guard.admit(role).await.map_err(|busy| {
        use crate::security::history_guard::Busy;
        let (status, message) = match busy {
            Busy::Role(m) => (StatusCode::TOO_MANY_REQUESTS, m),
            Busy::Server(m) => (StatusCode::SERVICE_UNAVAILABLE, m),
        };
        AppError(anyhow::Error::new(crate::api::Rejected(status, message)))
    })?;
    let interval_ms = generators::interval_for_range(range_str, detail);
    let series = history::load(
        &state.storage,
        sources,
        params.agg.as_deref().unwrap_or("sampling"),
        detail,
        window,
        interval_ms,
        Some(points_per_tag),
    )
    .await?;
    let full = detail == Some("full");
    let agg = params.agg.as_deref().unwrap_or("sampling");
    Ok(Loaded {
        series,
        window,
        interval_ms,
        points_per_tag: history::series_cap(agg, full, Some(points_per_tag)) as usize,
    })
}

/// The body of `GET /api/v1/history`, the shape `HistoryResponse` documents.
#[derive(serde::Serialize)]
pub(crate) struct HistoryBody {
    sensors: Vec<DataSourceSummary>,
    data: SeriesMap,
    range: String,
    interval: u64,
    /// Most points any series of this answer may have.
    points_per_tag: usize,
}

/// The `data` object: series by key, sorted as a `serde_json::Map` sorts them.
/// A key that comes again replaces the earlier series.
type SeriesMap = std::collections::BTreeMap<String, CompactSeries>;

/// One tag's series in the compact format: `values`, `times` (Unix ms), `min`
/// and `max` with `agg=minmax`, `start`, `interval`, `count` and
/// `downsampled` when samples were left out.
struct CompactSeries {
    tag: history::TagSeries,
    /// `min` and `max` are answered (empty when the band is missing).
    minmax: bool,
    start_ms: i64,
    interval_ms: u64,
}

impl CompactSeries {
    fn new(tag: history::TagSeries, minmax: bool, start: i64, interval_ms: u64) -> Self {
        let points = &tag.points;
        let (start_ms, interval_ms) = match (points.first(), points.last()) {
            (Some(first), Some(last)) => {
                let interval = if points.len() > 1 {
                    ((last.timestamp - first.timestamp) * 1000 / (points.len() as i64 - 1).max(1))
                        as u64
                } else {
                    interval_ms
                };
                (first.timestamp * 1000, interval)
            }
            _ => (start * 1000, interval_ms),
        };
        Self {
            tag,
            minmax,
            start_ms,
            interval_ms,
        }
    }
}

/// A sequence serialized from an iterator, without collecting it first.
struct SeqOf<F>(F);

impl<F, I, T> serde::Serialize for SeqOf<F>
where
    F: Fn() -> I,
    I: ExactSizeIterator<Item = T>,
    T: serde::Serialize,
{
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let items = (self.0)();
        let mut seq = serializer.serialize_seq(Some(items.len()))?;
        for item in items {
            seq.serialize_element(&item)?;
        }
        seq.end()
    }
}

impl serde::Serialize for CompactSeries {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let points = &self.tag.points;
        // Keys in the order a `serde_json::Map` sorts them, as before 0.76.2.
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("count", &points.len())?;
        if self.tag.downsampled && !points.is_empty() {
            // Some samples of the window are not in `values`: the answer was
            // thinned to the point cap, evenly over the whole window.
            map.serialize_entry("downsampled", &true)?;
        }
        map.serialize_entry("interval", &self.interval_ms)?;
        // An empty series has no band; `agg=minmax` still answers both arrays.
        let empty: &[f64] = &[];
        match &self.tag.band {
            Some((lo, hi)) if !points.is_empty() => {
                map.serialize_entry("max", hi)?;
                map.serialize_entry("min", lo)?;
            }
            _ if points.is_empty() && self.minmax => {
                map.serialize_entry("max", empty)?;
                map.serialize_entry("min", empty)?;
            }
            _ => {}
        }
        map.serialize_entry("start", &self.start_ms)?;
        map.serialize_entry(
            "times",
            &SeqOf(|| points.iter().map(|p| p.timestamp * 1000)),
        )?;
        map.serialize_entry("values", &SeqOf(|| points.iter().map(|p| p.value)))?;
        map.end()
    }
}

/// GET /api/v1/export/csv?sensor=X&range=30m — the history of one or more tags as CSV
///
/// The same points as `GET /api/v1/history` for the same `sensor` (one tag key or a
/// comma-separated list; empty is every tag), `device`, `screen`, `range`, `agg` and
/// `detail`: stored samples only. A tag with no stored sample has no value, and there are
/// no rows before the first one. Only tags of a simulated source type for which nothing was
/// ever stored have generated values.
///
/// Columns: `timestamp` (Unix seconds), then one per tag, named by its key. `agg=minmax`
/// adds `<key>.min` and `<key>.max` after each tag. A key with a comma, quote or line
/// break is quoted; one that starts with `=`, `+`, `-` or `@` gets a leading `'`, so a
/// spreadsheet does not run it as a formula.
///
/// Rows: one per time at which any of the tags has a sample, oldest first, so rows are not
/// evenly spaced. A cell is empty when that tag has no sample at that time; values are
/// never repeated or interpolated. Bad and stale readings are not stored, so they are gaps.
///
/// A window with more than 2000 samples per tag (10000 with `detail=full`) is thinned
/// evenly to the newest sample of each slice; `agg=avg` and `agg=minmax` give one row per
/// interval, at its start. The same point budget and role limits as `/history` apply
/// (`history:` in the config). For every raw sample use `GET /api/v1/data/export`.
#[utoipa::path(
    get,
    path = "/api/v1/export/csv",
    responses(
        (status = 200, description = "CSV file download", content_type = "text/csv", body = String),
        (status = 400, description = "Too many tags and rows for one file"),
    ),
    tag = "Data",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn export_csv(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Query(params): Query<DataQuery>,
) -> Result<impl IntoResponse, AppError> {
    let data_sources = history::filter_sources(
        state
            .storage
            .list_data_sources(params.screen.as_deref())
            .await?,
        params.sensor.as_deref(),
        params.device.as_deref().or(params.device_id.as_deref()),
    );
    let series = load_limited(&state, &user.role, &data_sources, &params, None)
        .await?
        .series;
    let keys: Vec<&str> = data_sources.iter().map(|ds| ds.key.as_str()).collect();
    let csv = csv::history_csv(&keys, &series).map_err(AppError::bad_request)?;

    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv".to_string()),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"export.csv\"".to_string(),
            ),
        ],
        csv,
    ))
}

/// GET /api/v1/data/export — programmatic data export with filtering, aggregation, pagination.
///
/// Query parameters:
/// - `from` / `to` — time range filter (ISO 8601 or unix timestamp)
/// - `device` — filter by device ID
/// - `metric` — filter by metric name
/// - `aggregation` — avg, min, max, count, sum (default: raw/no aggregation)
/// - `interval` — aggregation window (1m, 5m, 15m, 1h, 1d)
/// - `limit` / `offset` — pagination (default limit: 1000, max: 10000)
/// - `format` — json (default), csv. In CSV a device or metric with a comma, quote or line
///   break is quoted, and one a spreadsheet would run as a formula gets a leading `'`
#[utoipa::path(
    get,
    path = "/api/v1/data/export",
    responses(
        (status = 200, description = "JSON export, or CSV when format=csv", body = ExportResponse),
    ),
    tag = "Data",
    security(("api_key" = []), ("cookie_auth" = []))
)]
pub async fn export_data(
    State(state): State<AppState>,
    Query(params): Query<ExportQuery>,
) -> Result<axum::response::Response, AppError> {
    // Parse time range
    let from_ts = params
        .from
        .as_deref()
        .map(helpers::parse_time_param)
        .transpose()
        .map_err(AppError::bad_request)?;

    let to_ts = params
        .to
        .as_deref()
        .map(helpers::parse_time_param)
        .transpose()
        .map_err(AppError::bad_request)?;

    // Validate aggregation
    let agg = params.aggregation.as_deref().unwrap_or("");
    if !agg.is_empty() && !helpers::validate_aggregation(agg) {
        return Err(AppError::bad_request(format!(
            "Invalid aggregation '{}'. Must be one of: avg, min, max, count, sum",
            agg
        )));
    }
    let aggregation = if agg.is_empty() { None } else { Some(agg) };

    // Validate interval — required when aggregation is specified
    let intv = params.interval.as_deref().unwrap_or("");
    if aggregation.is_some() && intv.is_empty() {
        return Err(AppError::bad_request(
            "Interval is required when aggregation is specified. Use one of: 1m, 5m, 15m, 1h, 1d",
        ));
    }
    if !intv.is_empty() && !helpers::validate_interval(intv) {
        return Err(AppError::bad_request(format!(
            "Invalid interval '{}'. Must be one of: 1m, 5m, 15m, 1h, 1d",
            intv
        )));
    }
    let interval = if intv.is_empty() { None } else { Some(intv) };

    // Pagination with defaults and clamping
    let limit = params
        .limit
        .unwrap_or(helpers::DEFAULT_EXPORT_LIMIT)
        .min(helpers::MAX_EXPORT_LIMIT);
    let offset = params.offset.unwrap_or(0);

    // Query data
    let (rows, total) = state
        .storage
        .query_telemetry_export(
            params.device.as_deref(),
            params.metric.as_deref(),
            from_ts,
            to_ts,
            aggregation,
            interval,
            limit,
            offset,
        )
        .await?;

    // Determine response format
    let format = params.format.as_deref().unwrap_or("json");

    // Build meta
    let meta = ExportMeta {
        total,
        limit,
        offset,
        aggregation: aggregation.unwrap_or("raw").to_string(),
        interval: interval.unwrap_or("none").to_string(),
    };

    match format {
        "csv" => {
            // Stream CSV — build as string (SQLite already bounded by limit)
            let mut csv = String::with_capacity(rows.len() * 80);
            csv.push_str("timestamp,device,metric,value\n");
            for (ts, device, metric, value) in &rows {
                csv.push_str(&format!(
                    "{ts},{},{},{value}\n",
                    csv::field(device),
                    csv::field(metric)
                ));
            }
            Ok((
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "text/csv".to_string()),
                    (
                        header::CONTENT_DISPOSITION,
                        "attachment; filename=\"telemetry-export.csv\"".to_string(),
                    ),
                ],
                csv,
            )
                .into_response())
        }
        _ => {
            // JSON response
            let data: Vec<TelemetryExportRow> = rows
                .into_iter()
                .map(|(timestamp, device, metric, value)| TelemetryExportRow {
                    timestamp,
                    device,
                    metric,
                    value,
                })
                .collect();
            Ok(Json(ExportResponse { data, meta }).into_response())
        }
    }
}

/// Bucket width in ms of a history answer over `range` (a preset or
/// "startMs-endMs") with `agg` and at most `per_tag` points a tag, and the
/// range's nominal width: wider than nominal means the series was thinned.
/// For `sampling` the width is the slice each kept sample stands for.
pub(crate) fn history_bucket_ms(range: &str, agg: &str, per_tag: usize) -> (u64, u64) {
    let (start, end) = generators::parse_range(range);
    let nominal = generators::interval_for_range(range, None);
    let plan = history::plan(agg, false, start, end, nominal, Some(per_tag));
    (plan.bucket_secs.max(1) as u64 * 1000, nominal)
}
