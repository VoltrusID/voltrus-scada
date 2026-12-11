//! The last value of each internal tag (`crate::internal_tags`).

use anyhow::Result;

use super::Storage;

impl Storage {
    /// Store the value written to an internal tag.
    pub async fn set_internal_value(&self, key: &str, value: f64, ts_ms: i64) -> Result<()> {
        let key = key.to_string();
        self.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO internal_tag_values (key, value, ts_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, ts_ms = excluded.ts_ms",
                rusqlite::params![key, value, ts_ms],
            )?;
            Ok(())
        })
        .await
    }

    /// Every stored internal value: (key, value, ts_ms).
    pub async fn list_internal_values(&self) -> Result<Vec<(String, f64, i64)>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT key, value, ts_ms FROM internal_tag_values")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
    }
}
