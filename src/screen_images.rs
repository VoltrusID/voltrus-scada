//! The project's image library: bitmaps that image parts show by id
//! (docs/screen-format.md#images). An image's id is the SHA-256 of its bytes,
//! so the same bitmap uploaded or imported twice is stored once (a converter
//! deduplicates for free). The type is read from the bytes, never taken from
//! the caller: PNG, JPEG, GIF, BMP and WebP only (no SVG, which can carry
//! script). Bytes are stored base64 in `screen_images.data`, the form the
//! project file carries them in (section `images`).

use anyhow::{Context, Result, bail};
use base64::Engine;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

/// Largest image accepted, in bytes.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/bmp",
    "image/webp",
];

pub const TABLE_DDL: &str = "CREATE TABLE IF NOT EXISTS screen_images (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL DEFAULT '',
    mime TEXT NOT NULL,
    data TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
)";

/// What the bytes are: MIME type and pixel size (when the header says it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sniffed {
    pub mime: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

fn be16(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        b.get(i..i + 2)?.try_into().ok()?,
    )))
}
fn le16(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(
        b.get(i..i + 2)?.try_into().ok()?,
    )))
}
fn be32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn le32(b: &[u8], i: usize) -> Option<i32> {
    Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn le24(b: &[u8], i: usize) -> Option<u32> {
    let s = b.get(i..i + 3)?;
    Some(u32::from(s[0]) | (u32::from(s[1]) << 8) | (u32::from(s[2]) << 16))
}

/// The image type and size from its first bytes; None for anything else.
pub fn sniff(b: &[u8]) -> Option<Sniffed> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(Sniffed {
            mime: "image/png",
            width: be32(b, 16),
            height: be32(b, 20),
        });
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        return Some(Sniffed {
            mime: "image/gif",
            width: le16(b, 6),
            height: le16(b, 8),
        });
    }
    if b.starts_with(b"BM") && b.len() > 26 {
        let w = le32(b, 18).map(i32::unsigned_abs);
        let h = le32(b, 22).map(i32::unsigned_abs);
        return Some(Sniffed {
            mime: "image/bmp",
            width: w,
            height: h,
        });
    }
    if b.len() > 30 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        let (width, height) = match &b[12..16] {
            b"VP8X" => (le24(b, 24).map(|v| v + 1), le24(b, 27).map(|v| v + 1)),
            b"VP8 " => (
                le16(b, 26).map(|v| v & 0x3fff),
                le16(b, 28).map(|v| v & 0x3fff),
            ),
            b"VP8L" => {
                let bits = b
                    .get(21..25)
                    .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
                (
                    bits.map(|v| (v & 0x3fff) + 1),
                    bits.map(|v| ((v >> 14) & 0x3fff) + 1),
                )
            }
            _ => (None, None),
        };
        return Some(Sniffed {
            mime: "image/webp",
            width,
            height,
        });
    }
    if b.starts_with(&[0xff, 0xd8, 0xff]) {
        // Walk the markers to the first start-of-frame.
        let mut i = 2;
        let (mut width, mut height) = (None, None);
        while i + 9 < b.len() {
            if b[i] != 0xff {
                break;
            }
            let marker = b[i + 1];
            if marker == 0xd8 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
                i += 2;
                continue;
            }
            let Some(len) = be16(b, i + 2) else { break };
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
                height = be16(b, i + 5);
                width = be16(b, i + 7);
                break;
            }
            i += 2 + len as usize;
        }
        return Some(Sniffed {
            mime: "image/jpeg",
            width,
            height,
        });
    }
    None
}

/// The id of these bytes: lowercase hex SHA-256.
pub fn image_id(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// One stored image without its bytes.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ImageInfo {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: usize,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Check bytes for the library: type by content, size limit. Returns the id and what they are.
pub fn check(bytes: &[u8]) -> Result<(String, Sniffed)> {
    if bytes.is_empty() {
        bail!("the image is empty");
    }
    if bytes.len() > MAX_BYTES {
        bail!("the image is larger than {} MB", MAX_BYTES / (1024 * 1024));
    }
    let s = sniff(bytes).context("not a PNG, JPEG, GIF, BMP or WebP image")?;
    Ok((image_id(bytes), s))
}

/// Decode a project file's base64 image and check it; `id` and `mime` must match the bytes.
pub fn check_entry(id: &str, mime: &str, data: &str) -> Result<Vec<u8>> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .context("`data` is not base64")?;
    let (real, s) = check(&bytes)?;
    if !id.eq_ignore_ascii_case(&real) {
        bail!("`id` must be the SHA-256 of the image ({real})");
    }
    if mime != s.mime {
        bail!("`mime` is {mime} but the bytes are {}", s.mime);
    }
    Ok(bytes)
}

fn info_of(id: String, name: String, mime: String, data: &str) -> ImageInfo {
    // The header is enough for the size: decode the first ~1 KiB (JPEG markers may sit further; then it is unknown).
    let head_len = data.len().min(1368) / 4 * 4;
    let head = base64::engine::general_purpose::STANDARD
        .decode(&data[..head_len])
        .unwrap_or_default();
    let s = sniff(&head);
    let pad = data.bytes().rev().take_while(|b| *b == b'=').count();
    ImageInfo {
        id,
        name,
        mime,
        size: data.len() / 4 * 3 - pad.min(2),
        width: s.as_ref().and_then(|s| s.width),
        height: s.as_ref().and_then(|s| s.height),
    }
}

pub fn list(conn: &Connection) -> Result<Vec<ImageInfo>> {
    let mut stmt =
        conn.prepare("SELECT id, name, mime, data FROM screen_images ORDER BY name, id")?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .map(|(id, name, mime, data)| info_of(id, name, mime, &data))
        .collect())
}

/// The bytes and type of an image.
pub fn get(conn: &Connection, id: &str) -> Result<Option<(String, Vec<u8>)>> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT mime, data FROM screen_images WHERE id = ?1",
            [id.to_ascii_lowercase()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((mime, data)) = row else {
        return Ok(None);
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .context("stored image is not base64")?;
    Ok(Some((mime, bytes)))
}

/// Store checked bytes (the same bytes again keep their row; a new name is taken).
pub fn put(conn: &Connection, bytes: &[u8], name: &str) -> Result<ImageInfo> {
    let (id, s) = check(bytes)?;
    let now = crate::timeutil::now_millis() / 1000;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let name: String = name.chars().filter(|c| !c.is_control()).take(200).collect();
    conn.execute(
        "INSERT INTO screen_images (id, name, mime, data, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
         ON CONFLICT(id) DO UPDATE SET name = CASE WHEN excluded.name <> '' THEN excluded.name ELSE screen_images.name END, updated_at = excluded.updated_at",
        params![id, name, s.mime, data, now],
    )?;
    let name: String =
        conn.query_row("SELECT name FROM screen_images WHERE id = ?1", [&id], |r| {
            r.get(0)
        })?;
    Ok(ImageInfo {
        id,
        name,
        mime: s.mime.into(),
        size: bytes.len(),
        width: s.width,
        height: s.height,
    })
}

/// Screens whose draft or published rows show this image.
pub fn users(conn: &Connection, id: &str) -> Result<Vec<String>> {
    let mut out = std::collections::BTreeSet::new();
    for table in ["scada_equipment", "scada_equipment_published"] {
        let mut stmt = conn.prepare(&format!(
            "SELECT screen_id, config FROM {table} WHERE equipment_type = 'image' AND config LIKE ?1"
        ))?;
        let rows = stmt
            .query_map([format!("%{id}%")], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (screen, config) in rows {
            let c: serde_json::Value = serde_json::from_str(&config).unwrap_or_default();
            if crate::screen_parts::image_id(&c).as_deref() == Some(id) {
                out.insert(screen);
            }
        }
    }
    Ok(out.into_iter().collect())
}

pub fn delete(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn.execute(
        "DELETE FROM screen_images WHERE id = ?1",
        [id.to_ascii_lowercase()],
    )? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2×3 RGBA PNG.
    pub fn tiny_png() -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAYAAAC56t6BAAAAEUlEQVR4nGP4z8DwH4QZMBgAoXkL9U3EmgcAAAAASUVORK5CYII=")
            .unwrap()
    }

    #[test]
    fn sniffs_types_and_sizes() {
        assert_eq!(
            sniff(&tiny_png()),
            Some(Sniffed {
                mime: "image/png",
                width: Some(2),
                height: Some(3)
            })
        );
        let gif = b"GIF89a\x05\x00\x07\x00rest-of-gif";
        assert_eq!(
            sniff(gif),
            Some(Sniffed {
                mime: "image/gif",
                width: Some(5),
                height: Some(7)
            })
        );
        let mut bmp = vec![0u8; 54];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&10i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-4i32).to_le_bytes());
        assert_eq!(
            sniff(&bmp),
            Some(Sniffed {
                mime: "image/bmp",
                width: Some(10),
                height: Some(4)
            })
        );
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0, 0, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x20,
            0x00, 0x40, 3, 0, 0,
        ];
        assert_eq!(
            sniff(&jpeg),
            Some(Sniffed {
                mime: "image/jpeg",
                width: Some(64),
                height: Some(32)
            })
        );
        assert_eq!(sniff(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), None);
        assert_eq!(sniff(b""), None);
    }

    #[test]
    fn store_dedupes_by_content_and_checks_entries() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(TABLE_DDL).unwrap();
        let png = tiny_png();
        let a = put(&conn, &png, "logo.png").unwrap();
        let b = put(&conn, &png, "").unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(b.name, "logo.png");
        assert_eq!(a.id, image_id(&png));
        let listed = list(&conn).unwrap();
        assert_eq!(
            listed,
            vec![ImageInfo {
                id: a.id.clone(),
                name: "logo.png".into(),
                mime: "image/png".into(),
                size: png.len(),
                width: Some(2),
                height: Some(3)
            }]
        );
        assert_eq!(get(&conn, &a.id.to_uppercase()).unwrap().unwrap().1, png);
        assert!(put(&conn, b"<svg/>", "x.svg").is_err());
        let data = base64::engine::general_purpose::STANDARD.encode(&png);
        assert!(check_entry(&a.id, "image/png", &data).is_ok());
        assert!(
            check_entry(&a.id, "image/gif", &data)
                .unwrap_err()
                .to_string()
                .contains("bytes are image/png")
        );
        assert!(
            check_entry("00ff", "image/png", &data)
                .unwrap_err()
                .to_string()
                .contains("SHA-256")
        );
        assert!(check_entry(&a.id, "image/png", "***").is_err());
        assert!(delete(&conn, &a.id).unwrap());
        assert!(get(&conn, &a.id).unwrap().is_none());
    }
}
