//! History stores for Voltrus: its own SQLite historian against TimescaleDB
//! and QuestDB. See README.md next to this file for what is measured and how
//! to run it. Every phase prints one JSON line per measurement on stdout.
//!
//! The signal generator is a copy of the one in
//! `src/storage/tests/historian_bench.rs` (same classes, same mix, same
//! seed), so the SQLite sizes here match that benchmark's.

use anyhow::{bail, Context, Result};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::collections::HashSet;
use std::process::Command;
use std::time::{Duration, Instant, UNIX_EPOCH};
use tokio_postgres::binary_copy::BinaryCopyInWriter;
use tokio_postgres::types::Type;
use tokio_postgres::{Client, NoTls, SimpleQueryMessage};
use voltrus::storage::Storage;

/// 2023-11-14 22:00 UTC, hour aligned (the same base as historian_bench.rs).
const BASE: i64 = 1_699_999_200;
const MIX_TAGS: usize = 1000;
const PG_URL: &str = "host=127.0.0.1 port=55432 user=postgres password=bench dbname=postgres";
const QDB_PG_URL: &str = "host=127.0.0.1 port=58812 user=admin password=quest dbname=qdb";
const QDB_ILP: &str = "http::addr=127.0.0.1:59000;auto_flush=off;request_timeout=600000;";
const TS_CONTAINER: &str = "hs-timescale";
const QDB_CONTAINER: &str = "hs-questdb";

// ---------------------------------------------------------------- signals

#[derive(Clone, Copy, Debug)]
enum Class {
    SlowScaled,
    SlowFloat32,
    Setpoint,
    Digital,
    Counter,
    Totaliser,
    Noisy,
}

/// (class, tags out of 1000): the "every sample" mix of historian_bench.rs.
const CLASSES: [(Class, usize); 7] = [
    (Class::SlowScaled, 250),
    (Class::SlowFloat32, 200),
    (Class::Setpoint, 150),
    (Class::Digital, 200),
    (Class::Counter, 50),
    (Class::Totaliser, 50),
    (Class::Noisy, 100),
];

struct Signal {
    class: Class,
    state: f64,
    aux: f64,
    scale: f64,
}

impl Signal {
    fn new(class: Class, rng: &mut StdRng) -> Self {
        Self {
            class,
            state: match class {
                Class::Digital => (rng.random_bool(0.5)) as i64 as f64,
                Class::Setpoint => rng.random_range(10.0..90.0f64).round(),
                Class::Counter => rng.random_range(0..1_000_000) as f64,
                Class::Totaliser => rng.random_range(1000.0..50_000.0),
                _ => rng.random_range(20_000.0..40_000.0f64).round(),
            },
            aux: rng.random_range(0.0..std::f64::consts::TAU),
            scale: [0.1, 0.01, 0.001][rng.random_range(0..3)],
        }
    }

    fn next(&mut self, t: i64, rng: &mut StdRng) -> f64 {
        match self.class {
            Class::SlowScaled => {
                self.state += rng.random_range(-2.0..=2.0f64).round();
                self.state += (self.aux + t as f64 / 900.0).sin().round();
                (self.state * self.scale).clamp(0.0, 6553.5)
            }
            Class::SlowFloat32 => {
                self.state += rng.random_range(-2.0..=2.0f64).round();
                let v =
                    50.0 + (self.state - 30_000.0) * 0.0005 + (self.aux + t as f64 / 1800.0).sin();
                v as f32 as f64
            }
            Class::Setpoint => {
                if rng.random_bool(1.0 / 1800.0) {
                    self.state = rng.random_range(10.0..90.0f64).round();
                }
                self.state
            }
            Class::Digital => {
                if rng.random_bool(1.0 / 1200.0) {
                    self.state = 1.0 - self.state;
                }
                self.state
            }
            Class::Counter => {
                self.state += rng.random_range(0..3) as f64;
                self.state
            }
            Class::Totaliser => {
                self.state += 0.01 * (1.0 + rng.random_range(0.0..0.2));
                self.state
            }
            Class::Noisy => (50.0 + rng.random_range(-8.0..8.0f64)) as f32 as f64,
        }
    }
}

/// `tags` signals: the 1000-tag mix repeated. Tag `i` belongs to device
/// `plc{i/50}` and is named `tag{i}`; in TimescaleDB it is the integer `i`,
/// in QuestDB the symbol `plcNN/tagNNNNN`.
struct Plant {
    signals: Vec<Signal>,
    rng: StdRng,
}

impl Plant {
    fn new(tags: usize, seed: u64) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut signals = Vec::with_capacity(tags);
        while signals.len() < tags {
            for (class, count) in CLASSES {
                for _ in 0..count {
                    if signals.len() < tags {
                        signals.push(Signal::new(class, &mut rng));
                    }
                }
            }
        }
        Self { signals, rng }
    }

    /// One poll of every tag at second `t` after BASE.
    fn poll(&mut self, t: i64, out: &mut Vec<(u32, i64, f64)>) {
        for (i, s) in self.signals.iter_mut().enumerate() {
            out.push((i as u32, BASE + t, s.next(t, &mut self.rng)));
        }
    }
}

fn device(tag: u32) -> String {
    format!("plc{:03}", tag / 50)
}
fn metric(tag: u32) -> String {
    format!("tag{tag:05}")
}
fn symbol(tag: u32) -> String {
    format!("{}/{}", device(tag), metric(tag))
}

// ---------------------------------------------------------------- CPU clocks

/// CPU time of this process (all threads), user + system, in seconds.
fn self_cpu() -> f64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let tv = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    tv(ru.ru_utime) + tv(ru.ru_stime)
}

/// CPU seconds a container's cgroup has used so far.
fn container_cpu(name: &str) -> Result<f64> {
    let out = Command::new("docker")
        .args(["exec", name, "cat", "/sys/fs/cgroup/cpu.stat"])
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("usage_usec ") {
            return Ok(v.trim().parse::<f64>()? / 1e6);
        }
    }
    bail!("no usage_usec in {name}'s cpu.stat")
}

/// Anonymous memory of a container (process heap, not the page cache).
fn container_anon(name: &str) -> Result<u64> {
    let out = Command::new("docker")
        .args(["exec", name, "cat", "/sys/fs/cgroup/memory.stat"])
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("anon ") {
            return Ok(v.trim().parse()?);
        }
    }
    bail!("no anon in {name}'s memory.stat")
}

fn container_mem(name: &str, file: &str) -> Result<u64> {
    let out = Command::new("docker")
        .args(["exec", name, "cat", &format!("/sys/fs/cgroup/{file}")])
        .output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().parse()?)
}

/// Resets a container's memory.peak (cgroup v2: any write resets it).
fn reset_peak(name: &str) {
    let _ = Command::new("docker")
        .args(["exec", name, "sh", "-c", "echo 0 > /sys/fs/cgroup/memory.peak"])
        .output();
}

fn emit(v: String) {
    println!("{v}");
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i]
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    pct(&v, 0.5)
}

// ---------------------------------------------------------------- stores

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Store {
    Sqlite,
    Timescale,
    Questdb,
}

impl Store {
    fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "sqlite" => Store::Sqlite,
            "timescale" => Store::Timescale,
            "questdb" => Store::Questdb,
            _ => bail!("store is sqlite, timescale or questdb"),
        })
    }
    fn name(self) -> &'static str {
        match self {
            Store::Sqlite => "sqlite",
            Store::Timescale => "timescale",
            Store::Questdb => "questdb",
        }
    }
    fn container(self) -> Option<&'static str> {
        match self {
            Store::Sqlite => None,
            Store::Timescale => Some(TS_CONTAINER),
            Store::Questdb => Some(QDB_CONTAINER),
        }
    }
}

async fn pg(url: &str) -> Result<Client> {
    let (client, conn) = tokio_postgres::connect(url, NoTls).await?;
    tokio::spawn(async move {
        if let Err(e) = conn.await {
            eprintln!("connection: {e}");
        }
    });
    Ok(client)
}

/// One writer per store. Every write is one batch of samples, and returns
/// only when the store has accepted it (committed for SQLite and
/// TimescaleDB, written to QuestDB's WAL for QuestDB).
enum Writer {
    Sqlite(Storage),
    Timescale(Client),
    Questdb(questdb::ingress::Sender),
}

async fn open(store: Store, sqlite_path: &str, fresh: bool) -> Result<Writer> {
    Ok(match store {
        Store::Sqlite => {
            if fresh {
                for ext in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{sqlite_path}{ext}"));
                }
            }
            Writer::Sqlite(Storage::new(sqlite_path)?)
        }
        Store::Timescale => {
            let c = pg(PG_URL).await?;
            if fresh {
                c.batch_execute(
                    "drop table if exists samples;
                     create table samples (ts timestamptz not null, tag int not null, value double precision not null);
                     select create_hypertable('samples', by_range('ts', interval '1 hour'));
                     create index on samples (tag, ts desc);
                     alter table samples set (timescaledb.compress, timescaledb.compress_segmentby = 'tag', timescaledb.compress_orderby = 'ts');",
                )
                .await?;
            }
            Writer::Timescale(c)
        }
        Store::Questdb => {
            if fresh {
                let c = pg(QDB_PG_URL).await?;
                c.simple_query("drop table if exists samples").await?;
                c.simple_query(
                    "create table samples (ts timestamp, tag symbol capacity 16384 cache, value double) \
                     timestamp(ts) partition by hour wal",
                )
                .await?;
            }
            Writer::Questdb(questdb::ingress::Sender::from_conf(QDB_ILP)?)
        }
    })
}

impl Writer {
    async fn write(&mut self, rows: &[(u32, i64, f64)], names: &Names) -> Result<()> {
        match self {
            Writer::Sqlite(s) => {
                let records: Vec<(String, i64, String, f64)> = rows
                    .iter()
                    .map(|&(tag, ts, v)| {
                        (
                            names.device[tag as usize].clone(),
                            ts,
                            names.metric[tag as usize].clone(),
                            v,
                        )
                    })
                    .collect();
                s.insert_batch(&records).await
            }
            Writer::Timescale(c) => {
                let sink = c
                    .copy_in("copy samples (ts, tag, value) from stdin binary")
                    .await?;
                let w = BinaryCopyInWriter::new(sink, &[Type::TIMESTAMPTZ, Type::INT4, Type::FLOAT8]);
                let mut w = std::pin::pin!(w);
                for &(tag, ts, v) in rows {
                    let t = UNIX_EPOCH + Duration::from_secs(ts as u64);
                    w.as_mut().write(&[&t, &(tag as i32), &v]).await?;
                }
                w.finish().await?;
                Ok(())
            }
            Writer::Questdb(sender) => {
                let mut buf = sender.new_buffer();
                for &(tag, ts, v) in rows {
                    buf.table("samples")?
                        .symbol("tag", &names.symbol[tag as usize])?
                        .column_f64("value", v)?
                        .at(questdb::ingress::TimestampNanos::new(ts * 1_000_000_000))?;
                }
                // The HTTP sender is blocking; it returns when QuestDB has the
                // rows in its write-ahead log.
                tokio::task::block_in_place(|| sender.flush(&mut buf))?;
                Ok(())
            }
        }
    }
}

struct Names {
    device: Vec<String>,
    metric: Vec<String>,
    symbol: Vec<String>,
}

impl Names {
    fn new(tags: usize) -> Self {
        let r = 0..tags as u32;
        Self {
            device: r.clone().map(device).collect(),
            metric: r.clone().map(metric).collect(),
            symbol: r.map(symbol).collect(),
        }
    }
}

async fn qdb_count(c: &Client) -> Result<i64> {
    first_i64(c, "select count() from samples").await
}

async fn first_i64(c: &Client, sql: &str) -> Result<i64> {
    for m in c.simple_query(sql).await? {
        if let SimpleQueryMessage::Row(r) = m {
            return Ok(r.get(0).unwrap_or("0").parse()?);
        }
    }
    Ok(0)
}

async fn rows_of(c: &Client, sql: &str) -> Result<usize> {
    Ok(c.simple_query(sql)
        .await?
        .iter()
        .filter(|m| matches!(m, SimpleQueryMessage::Row(_)))
        .count())
}

fn du_bytes(container: &str, path: &str) -> Result<u64> {
    let out = Command::new("docker")
        .args(["exec", container, "sh", "-c", &format!("du -sbc {path} | tail -1")])
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0))
}

// ---------------------------------------------------------------- load

/// Backfill `hours` hours of `tags` tags at 1 s, in batches of `batch_secs`
/// seconds, as fast as the store takes them. After each hour the store's own
/// compression runs on the hours before it (SQLite: Voltrus' packer;
/// TimescaleDB: compress_chunk; QuestDB OSS has none), so the last hour stays
/// uncompressed, as in a running system.
async fn load(store: Store, tags: usize, hours: i64, batch_secs: i64, sqlite_path: &str) -> Result<()> {
    let names = Names::new(tags);
    let mut w = open(store, sqlite_path, true).await?;
    let mut plant = Plant::new(tags, 42);
    let ctl = match store {
        Store::Timescale => Some(pg(PG_URL).await?),
        Store::Questdb => Some(pg(QDB_PG_URL).await?),
        Store::Sqlite => None,
    };
    if let Some(c) = store.container() {
        reset_peak(c);
    }
    let (mut tot_wall, mut tot_cli, mut tot_srv) = (0.0, 0.0, 0.0);
    let (mut tot_cwall, mut tot_ccli, mut tot_csrv) = (0.0, 0.0, 0.0);
    for h in 0..hours {
        // Generate the hour first, so the clocks below see only the store.
        let mut hour: Vec<(u32, i64, f64)> = Vec::with_capacity(tags * 3600);
        for s in 0..3600 {
            plant.poll(h * 3600 + s, &mut hour);
        }
        let (c0, s0, t0) = (self_cpu(), srv_cpu(store)?, Instant::now());
        for chunk in hour.chunks(tags * batch_secs as usize) {
            w.write(chunk, &names).await?;
        }
        let wall = t0.elapsed().as_secs_f64();
        let (cli, srv) = (self_cpu() - c0, srv_cpu(store)? - s0);

        // Compress what is now older than the newest hour.
        let (c1, s1, t1) = (self_cpu(), srv_cpu(store)?, Instant::now());
        if h >= 1 {
            let before = BASE + h * 3600;
            match (&w, &ctl) {
                (Writer::Sqlite(s), _) => {
                    s.pack_history(before, usize::MAX).await?;
                }
                (Writer::Timescale(_), Some(c)) => {
                    c.batch_execute(&format!(
                        "select compress_chunk(c, if_not_compressed => true) from show_chunks('samples', older_than => to_timestamp({before})) c"
                    ))
                    .await?;
                }
                _ => {}
            }
        }
        let cwall = t1.elapsed().as_secs_f64();
        let (ccli, csrv) = (self_cpu() - c1, srv_cpu(store)? - s1);
        let n = hour.len() as f64;
        emit(format!(
            r#"{{"phase":"load","store":"{}","hour":{h},"samples":{n},"write_s":{wall:.3},"rate":{:.0},"client_cpu_s":{cli:.3},"server_cpu_s":{srv:.3},"cpu_us_per_sample":{:.3},"compress_s":{cwall:.3},"compress_client_cpu_s":{ccli:.3},"compress_server_cpu_s":{csrv:.3}}}"#,
            store.name(),
            n / wall,
            (cli + srv) / n * 1e6
        ));
        tot_wall += wall;
        tot_cli += cli;
        tot_srv += srv;
        tot_cwall += cwall;
        tot_ccli += ccli;
        tot_csrv += csrv;
    }
    // QuestDB applies its WAL in the background: the data is queryable only
    // when the count reaches what was sent. That wait counts as load time.
    let mut visible_wait = 0.0;
    if store == Store::Questdb {
        // A fresh connection: QuestDB closes idle PostgreSQL-wire sessions.
        let c = &pg(QDB_PG_URL).await?;
        let want = tags as i64 * hours * 3600;
        let (s0, t0) = (srv_cpu(store)?, Instant::now());
        while qdb_count(c).await? < want {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if t0.elapsed() > Duration::from_secs(1800) {
                bail!("QuestDB did not apply its WAL in 30 min");
            }
        }
        visible_wait = t0.elapsed().as_secs_f64();
        tot_srv += srv_cpu(store)? - s0;
    }
    let n = (tags as i64 * hours * 3600) as f64;
    let peak = store.container().map(|c| container_mem(c, "memory.peak").unwrap_or(0)).unwrap_or(0);
    let anon = store.container().map(|c| container_anon(c).unwrap_or(0)).unwrap_or(0);
    emit(format!(
        r#"{{"phase":"load_total","store":"{}","tags":{tags},"hours":{hours},"batch_secs":{batch_secs},"samples":{n},"write_s":{tot_wall:.2},"visible_wait_s":{visible_wait:.2},"rate":{:.0},"client_cpu_s":{tot_cli:.2},"server_cpu_s":{tot_srv:.2},"cpu_us_per_sample":{:.3},"compress_s":{tot_cwall:.2},"compress_client_cpu_s":{tot_ccli:.2},"compress_server_cpu_s":{tot_csrv:.2},"server_anon_mem_end":{anon},"server_mem_peak_incl_cache":{peak}}}"#,
        store.name(),
        n / (tot_wall + visible_wait),
        (tot_cli + tot_srv) / n * 1e6
    ));
    Ok(())
}

fn srv_cpu(store: Store) -> Result<f64> {
    match store.container() {
        Some(c) => container_cpu(c),
        None => Ok(0.0),
    }
}

// ---------------------------------------------------------------- size

/// Size after the store's compression has run on everything, the newest hour
/// included (SQLite: packed; TimescaleDB: every chunk compressed; QuestDB:
/// after its applied WAL segments are purged).
async fn size(store: Store, hours: i64, sqlite_path: &str) -> Result<()> {
    let end = BASE + hours * 3600;
    let t0 = Instant::now();
    let (bytes, samples, detail) = match store {
        Store::Sqlite => {
            let s = Storage::new(sqlite_path)?;
            s.pack_history(end, usize::MAX).await?;
            s.with_conn(|c| Ok(c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM")?)).await?;
            let st = s.get_compression_stats().await?;
            let used = s
                .with_conn(|c| {
                    let p: i64 = c.query_row("PRAGMA page_count", [], |r| r.get(0))?;
                    let f: i64 = c.query_row("PRAGMA freelist_count", [], |r| r.get(0))?;
                    let z: i64 = c.query_row("PRAGMA page_size", [], |r| r.get(0))?;
                    Ok(((p - f) * z) as u64)
                })
                .await?;
            // The schema of an empty Voltrus database is not history.
            let empty_path = format!("{sqlite_path}.empty");
            let _ = std::fs::remove_file(&empty_path);
            let e = Storage::new(&empty_path)?;
            let empty = e
                .with_conn(|c| {
                    c.execute_batch("VACUUM")?;
                    let p: i64 = c.query_row("PRAGMA page_count", [], |r| r.get(0))?;
                    let z: i64 = c.query_row("PRAGMA page_size", [], |r| r.get(0))?;
                    Ok((p * z) as u64)
                })
                .await?;
            drop(e);
            for ext in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{empty_path}{ext}"));
            }
            let used = used - empty;
            let samples = st.packed.samples as i64 + st.hot_rows as i64;
            (used, samples, format!(r#""packed_samples":{},"raw_rows":{}"#, st.packed.samples, st.hot_rows))
        }
        Store::Timescale => {
            let c = pg(PG_URL).await?;
            c.batch_execute("select compress_chunk(c, if_not_compressed => true) from show_chunks('samples') c").await?;
            let total = first_i64(&c, "select hypertable_size('samples')").await? as u64;
            let n = first_i64(&c, "select count(*) from samples").await?;
            let before = first_i64(&c, "select coalesce(sum(before_compression_total_bytes),0)::bigint from chunk_compression_stats('samples')").await?;
            let after = first_i64(&c, "select coalesce(sum(after_compression_total_bytes),0)::bigint from chunk_compression_stats('samples')").await?;
            let compressed = first_i64(&c, "select count(*) from chunk_compression_stats('samples') where compression_status = 'Compressed'").await?;
            (total, n, format!(r#""compressed_chunks":{compressed},"before_compression_bytes":{before},"after_compression_bytes":{after}"#))
        }
        Store::Questdb => {
            let c = pg(QDB_PG_URL).await?;
            let n = qdb_count(&c).await?;
            // Applied WAL segments are deleted in the background; wait until
            // the WAL stops shrinking (at most 5 min).
            let mut last = u64::MAX;
            for _ in 0..60 {
                let w = du_bytes(QDB_CONTAINER, "/var/lib/questdb/db/samples~*/wal*")?;
                if w >= last {
                    break;
                }
                last = w;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            let dir = du_bytes(QDB_CONTAINER, "/var/lib/questdb/db/samples~*")?;
            let wal = du_bytes(QDB_CONTAINER, "/var/lib/questdb/db/samples~*/wal*")?;
            (dir, n, format!(r#""wal_bytes":{wal}"#))
        }
    };
    let _ = t0;
    emit(format!(
        r#"{{"phase":"size","store":"{}","bytes":{bytes},"samples":{samples},"bytes_per_sample":{:.3},{detail}}}"#,
        store.name(),
        bytes as f64 / samples as f64
    ));
    Ok(())
}

// ---------------------------------------------------------------- queries

/// The trend and historian queries a SCADA screen or report makes. `end` is
/// the end of the loaded data. Each is run once to warm up, then `reps`
/// times; the median is reported.
async fn queries(store: Store, hours: i64, reps: usize, sqlite_path: &str) -> Result<()> {
    let end = BASE + hours * 3600;
    let day = end - 86_400.min(hours * 3600);
    let tag: u32 = 7; // a SlowScaled tag on plc000
    let tags50: Vec<u32> = (0..50).collect(); // all of plc000
    let (a, b) = (7u32, 260u32); // a scaled and a float32 tag
    let names = Names::new(1000);
    type Q = (&'static str, String);
    let ts_sql = |sql: &str| sql.to_string();
    let in50 = tags50.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(",");
    let sym50 = tags50.iter().map(|t| format!("'{}'", names.symbol[*t as usize])).collect::<Vec<_>>().join(",");
    let t = |s: i64| format!("to_timestamp({s})");
    let q = |s: i64| format!("{}", s * 1_000_000); // QuestDB timestamps in µs

    let list: Vec<Q> = match store {
        Store::Timescale => vec![
            ("raw_1tag_1h", ts_sql(&format!("select ts, value from samples where tag = {tag} and ts >= {} and ts < {} order by ts", t(end - 3600), t(end)))),
            ("raw_1tag_1h_old", ts_sql(&format!("select ts, value from samples where tag = {tag} and ts >= {} and ts < {} order by ts", t(day), t(day + 3600)))),
            ("1min_1tag_24h", ts_sql(&format!("select time_bucket('1 minute', ts) b, min(value), avg(value), max(value) from samples where tag = {tag} and ts >= {} and ts < {} group by b order by b", t(day), t(end)))),
            ("5min_50tags_24h", ts_sql(&format!("select tag, time_bucket('5 minutes', ts) b, min(value), avg(value), max(value) from samples where tag in ({in50}) and ts >= {} and ts < {} group by tag, b order by tag, b", t(day), t(end)))),
            ("latest_all_tags", ts_sql(&format!("select distinct on (tag) tag, ts, value from samples where ts >= {} order by tag, ts desc", t(end - 3600)))),
            ("align_2tags_1h", ts_sql(&format!("select x.ts, x.value, y.value from samples x left join lateral (select value from samples s where s.tag = {b} and s.ts <= x.ts and s.ts > x.ts - interval '1 hour' order by s.ts desc limit 1) y on true where x.tag = {a} and x.ts >= {} and x.ts < {} order by x.ts", t(end - 3600), t(end)))),
        ],
        Store::Questdb => vec![
            ("raw_1tag_1h", format!("select ts, value from samples where tag = '{}' and ts >= {} and ts < {} order by ts", names.symbol[tag as usize], q(end - 3600), q(end))),
            ("raw_1tag_1h_old", format!("select ts, value from samples where tag = '{}' and ts >= {} and ts < {} order by ts", names.symbol[tag as usize], q(day), q(day + 3600))),
            ("1min_1tag_24h", format!("select ts, min(value), avg(value), max(value) from samples where tag = '{}' and ts >= {} and ts < {} sample by 1m align to calendar", names.symbol[tag as usize], q(day), q(end))),
            ("5min_50tags_24h", format!("select ts, tag, min(value), avg(value), max(value) from samples where tag in ({sym50}) and ts >= {} and ts < {} sample by 5m align to calendar", q(day), q(end))),
            ("latest_all_tags", format!("select tag, ts, value from samples where ts >= {} latest on ts partition by tag", q(end - 3600))),
            ("align_2tags_1h", format!("select x.ts, x.value, y.value from (select ts, value from samples where tag = '{}' and ts >= {} and ts < {}) x asof join (select ts, value from samples where tag = '{}' and ts >= {} and ts < {}) y", names.symbol[a as usize], q(end - 3600), q(end), names.symbol[b as usize], q(end - 7200), q(end))),
        ],
        Store::Sqlite => vec![],
    };

    if store == Store::Sqlite {
        let s = Storage::new(sqlite_path)?;
        let dev = device(tag);
        let m = metric(tag);
        let one: HashSet<String> = [m.clone()].into_iter().collect();
        macro_rules! timed {
            ($label:expr, $body:expr) => {{
                let _ = $body; // warm-up
                let mut times = vec![];
                let mut rows = 0usize;
                for _ in 0..reps {
                    let t0 = Instant::now();
                    rows = $body;
                    times.push(t0.elapsed().as_secs_f64() * 1000.0);
                }
                emit(format!(
                    r#"{{"phase":"query","store":"sqlite","query":"{}","rows":{rows},"median_ms":{:.2},"runs_ms":{:?}}}"#,
                    $label, median(times.clone()), times.iter().map(|t| (t * 100.0).round() / 100.0).collect::<Vec<_>>()
                ));
            }};
        }
        timed!("raw_1tag_1h", s.query_history(&dev, &m, end - 3600, end - 1).await?.len());
        timed!("raw_1tag_1h_old", s.query_history(&dev, &m, day, day + 3599).await?.len());
        timed!("1min_1tag_24h", s.query_device_series(&dev, day, end - 1, 60, Some(one.clone())).await?.values().map(|v| v.len()).sum::<usize>());
        timed!("5min_50tags_24h", s.query_device_series(&dev, day, end - 1, 300, None).await?.values().map(|v| v.len()).sum::<usize>());
        emit(r#"{"phase":"query","store":"sqlite","query":"latest_all_tags","skipped":"Voltrus serves current values from its in-memory cache, not the historian"}"#.into());
        emit(r#"{"phase":"query","store":"sqlite","query":"align_2tags_1h","skipped":"no as-of join in the Voltrus historian API"}"#.into());
        return Ok(());
    }

    let c = pg(if store == Store::Timescale { PG_URL } else { QDB_PG_URL }).await?;
    for (label, sql) in list {
        let _ = rows_of(&c, &sql).await.with_context(|| format!("{label}: {sql}"))?;
        let mut times = vec![];
        let mut rows = 0;
        for _ in 0..reps {
            let t0 = Instant::now();
            rows = rows_of(&c, &sql).await?;
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        emit(format!(
            r#"{{"phase":"query","store":"{}","query":"{label}","rows":{rows},"median_ms":{:.2},"runs_ms":{:?}}}"#,
            store.name(),
            median(times.clone()),
            times.iter().map(|t| (t * 100.0).round() / 100.0).collect::<Vec<_>>()
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- live

/// A live site: `tags` tags polled every second, one write per second, for
/// `secs` seconds, continuing after the loaded data. Reports write latency
/// (send to accepted), for QuestDB also send to queryable, and the server's
/// CPU share and memory.
async fn live(store: Store, tags: usize, secs: i64, start: i64, sqlite_path: &str) -> Result<()> {
    let names = Names::new(tags);
    let mut w = open(store, sqlite_path, false).await?;
    let ctl = if store == Store::Questdb { Some(pg(QDB_PG_URL).await?) } else { None };
    let mut plant = Plant::new(tags, 4242);
    if let Some(c) = store.container() {
        reset_peak(c);
    }
    let (c0, s0, t0) = (self_cpu(), srv_cpu(store)?, Instant::now());
    let mut lat = vec![];
    let mut vis = vec![];
    let mut late = 0;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
    let mut batch = Vec::with_capacity(tags);
    for s in 0..secs {
        tick.tick().await;
        batch.clear();
        let t = start + s;
        plant.poll(t - BASE, &mut batch);
        let t1 = Instant::now();
        w.write(&batch, &names).await?;
        let l = t1.elapsed().as_secs_f64() * 1000.0;
        if l > 1000.0 {
            late += 1;
        }
        lat.push(l);
        if let (Some(c), true) = (&ctl, s % 10 == 0) {
            // Time until the second just written can be read back. Probed on
            // every 10th write only, so the probe's own queries add little
            // to the server CPU measured over the run.
            let sql = format!("select count() from samples where ts = {}", t * 1_000_000);
            loop {
                if first_i64(c, &sql).await? >= tags as i64 {
                    break;
                }
                if t1.elapsed() > Duration::from_secs(30) {
                    bail!("second {t} not visible after 30 s");
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            vis.push(t1.elapsed().as_secs_f64() * 1000.0);
        }
    }
    let wall = t0.elapsed().as_secs_f64();
    let (cli, srv) = (self_cpu() - c0, srv_cpu(store)? - s0);
    lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
    vis.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let (mem, peak) = match store.container() {
        Some(c) => (container_anon(c)?, container_mem(c, "memory.peak")?),
        None => (0, 0),
    };
    emit(format!(
        r#"{{"phase":"live","store":"{}","tags":{tags},"secs":{secs},"write_p50_ms":{:.2},"write_p99_ms":{:.2},"write_max_ms":{:.2},"writes_over_1s":{late},"visible_p50_ms":{:.2},"visible_p99_ms":{:.2},"client_cpu_pct":{:.2},"server_cpu_pct":{:.2},"server_anon_mem":{mem},"server_mem_peak_incl_cache":{peak}}}"#,
        store.name(),
        pct(&lat, 0.5),
        pct(&lat, 0.99),
        lat.last().copied().unwrap_or(f64::NAN),
        if vis.is_empty() { pct(&lat, 0.5) } else { pct(&vis, 0.5) },
        if vis.is_empty() { pct(&lat, 0.99) } else { pct(&vis, 0.99) },
        cli / wall * 100.0,
        srv / wall * 100.0
    ));
    Ok(())
}

// ---------------------------------------------------------------- main

fn arg<T: std::str::FromStr>(args: &[String], key: &str, default: T) -> T {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("");
    let store = Store::parse(args.get(2).map(String::as_str).unwrap_or(""))?;
    let sqlite_path: String = arg(&args, "--sqlite", "/tmp/hs-bench/voltrus.db".to_string());
    if let Some(dir) = std::path::Path::new(&sqlite_path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    let hours = arg(&args, "--hours", 24i64);
    match cmd {
        "load" => load(store, arg(&args, "--tags", MIX_TAGS), hours, arg(&args, "--batch-secs", 60), &sqlite_path).await,
        "size" => size(store, hours, &sqlite_path).await,
        "query" => queries(store, hours, arg(&args, "--reps", 7), &sqlite_path).await,
        "live" => live(
            store,
            arg(&args, "--tags", 10_000),
            arg(&args, "--secs", 180),
            BASE + arg(&args, "--start-hour", hours + 1) * 3600,
            &sqlite_path,
        )
        .await,
        _ => bail!("usage: historian-sinks load|size|query|live sqlite|timescale|questdb [--tags N] [--hours H] [--batch-secs S] [--reps R] [--secs S] [--sqlite PATH]"),
    }
}
