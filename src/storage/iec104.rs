use super::Storage;
use anyhow::Context;

use crate::models::{Iec104Device, Iec104Station};

type Row = (i64, String, String, i64, i64);

fn row_to_device(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

/// The station of a row: the `config` JSON with the `name` column as its name (a project file
/// writes the two columns; the name in the JSON, if any, does not count).
fn device((id, name, config, created_at, updated_at): Row) -> anyhow::Result<Iec104Device> {
    let mut value: serde_json::Value = serde_json::from_str(&config)
        .with_context(|| format!("IEC 104 station {id} ({name}): configuration is not JSON"))?;
    let obj = value.as_object_mut().ok_or_else(|| {
        anyhow::anyhow!("IEC 104 station {id} ({name}): configuration is not an object")
    })?;
    obj.insert("name".into(), serde_json::Value::String(name.clone()));
    let station: Iec104Station = serde_json::from_value(value)
        .with_context(|| format!("IEC 104 station {id} ({name}): configuration does not parse"))?;
    Ok(Iec104Device {
        id,
        station,
        created_at,
        updated_at,
    })
}

/// The configuration JSON without the name (that is the `name` column).
fn config_json(station: &Iec104Station) -> anyhow::Result<String> {
    let mut value = serde_json::to_value(station)?;
    if let Some(obj) = value.as_object_mut() {
        obj.remove("name");
    }
    Ok(value.to_string())
}

impl Storage {
    /// Store a new station; returns its id.
    pub async fn create_iec104_device(&self, station: &Iec104Station) -> anyhow::Result<i64> {
        let conn = self.conn.clone();
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        let config = config_json(station)?;
        let name = station.name.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            conn.execute(
                "INSERT INTO iec104_devices (name, config, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
                rusqlite::params![name, config, now],
            )
            .context("Insert IEC 104 station failed")?;
            Ok(conn.last_insert_rowid())
        })
        .await
        .context("Task join failed")?
    }

    /// Every station whose configuration parses; a broken one is logged and left out, so one
    /// bad row (for example from a hand-edited project file) does not stop the others.
    pub async fn list_iec104_devices(&self) -> anyhow::Result<Vec<Iec104Device>> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT id, name, config, created_at, updated_at FROM iec104_devices ORDER BY id",
            )?;
            let rows = stmt
                .query_map([], row_to_device)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows
                .into_iter()
                .filter_map(|r| device(r).map_err(|e| tracing::warn!("{e:#}")).ok())
                .collect())
        })
        .await
        .context("Task join failed")?
    }

    pub async fn get_iec104_device(&self, id: i64) -> anyhow::Result<Option<Iec104Device>> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let row = conn.query_row(
                "SELECT id, name, config, created_at, updated_at FROM iec104_devices WHERE id = ?1",
                rusqlite::params![id],
                row_to_device,
            );
            match row {
                Ok(r) => device(r).map(Some),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(e.into()),
            }
        })
        .await
        .context("Task join failed")?
    }

    /// Replace a station's configuration. False when there is no such station.
    pub async fn update_iec104_device(
        &self,
        id: i64,
        station: &Iec104Station,
    ) -> anyhow::Result<bool> {
        let conn = self.conn.clone();
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        let config = config_json(station)?;
        let name = station.name.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let n = conn.execute(
                "UPDATE iec104_devices SET name = ?1, config = ?2, updated_at = ?3 WHERE id = ?4",
                rusqlite::params![name, config, now, id],
            )?;
            Ok(n > 0)
        })
        .await
        .context("Task join failed")?
    }

    pub async fn delete_iec104_device(&self, id: i64) -> anyhow::Result<bool> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            Ok(conn.execute(
                "DELETE FROM iec104_devices WHERE id = ?1",
                rusqlite::params![id],
            )? > 0)
        })
        .await
        .context("Task join failed")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stations_round_trip() {
        let storage = Storage::new_in_memory().unwrap();
        let station: Iec104Station = serde_json::from_str(r#"{"name":"S","endpoints":["10.0.0.5:2404"],"points":[{"name":"cb","ca":1,"ioa":1001}]}"#).unwrap();
        let id = storage.create_iec104_device(&station).await.unwrap();
        let got = storage.get_iec104_device(id).await.unwrap().unwrap();
        assert_eq!(got.station, station);
        assert_eq!(got.cache_id(), format!("iec104_{id}"));
        let mut changed = station.clone();
        changed.gi_interval_secs = 0;
        assert!(storage.update_iec104_device(id, &changed).await.unwrap());
        assert_eq!(
            storage.list_iec104_devices().await.unwrap()[0]
                .station
                .gi_interval_secs,
            0
        );
        assert!(storage.delete_iec104_device(id).await.unwrap());
        assert!(storage.get_iec104_device(id).await.unwrap().is_none());
        assert!(!storage.update_iec104_device(id, &changed).await.unwrap());
    }

    #[tokio::test]
    async fn the_name_column_wins_and_a_broken_row_is_left_out() {
        let storage = Storage::new_in_memory().unwrap();
        {
            let conn = storage.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO iec104_devices (name, config, created_at, updated_at) VALUES
                 ('GI A', '{\"name\":\"old\",\"endpoints\":[\"10.0.0.5\"]}', 0, 0),
                 ('broken', '{\"endpoints\":[\"x\"],\"typo\":1}', 0, 0)",
                [],
            )
            .unwrap();
        }
        let list = storage.list_iec104_devices().await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].station.name, "GI A");
        assert!(storage.get_iec104_device(2).await.is_err());
    }
}
