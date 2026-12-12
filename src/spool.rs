//! An append-only file that keeps what is waiting to be written somewhere else
//! (the historian's database, an MQTT broker) across a crash of the process.
//!
//! Layout: a header (`VSPOOL1\n`, then a 32-character hex id and `\n`) and frames.
//! A frame is `len: u32 LE`, `crc32(seq ‖ payload): u32 LE`, `seq: u64 LE`, then
//! `len` payload bytes. Frames are appended in sequence order. A frame cut short
//! by a crash, or one whose checksum does not match, ends the file: it and
//! everything after it are cut off when the spool is opened.
//!
//! The spool does not know what was delivered. Its owner keeps the sequence
//! number of the last delivered frame next to the delivered data (the historian
//! writes it in the same database transaction as the rows, see
//! `Storage::insert_batch_marked`), so a crash between the delivery and the next
//! step never delivers a frame twice or loses one. Frames are keyed by the
//! spool's random id, so a delivery mark that came from somewhere else (a
//! database copied from the partner of a redundant pair) never matches.
//!
//! The owner calls [`Spool::reset`] when nothing is pending, and
//! [`Spool::rewrite`] when the file holds far more than what is still pending.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

const MAGIC: &[u8; 8] = b"VSPOOL1\n";
const HEADER_LEN: u64 = 8 + 32 + 1;
const FRAME_HEAD: usize = 4 + 4 + 8;
/// Largest payload a frame may carry; a longer length field means a torn file.
pub const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;

/// One frame read back from the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub seq: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug)]
pub struct Spool {
    path: PathBuf,
    file: File,
    id: String,
    next_seq: u64,
    len: u64,
    sync: bool,
}

impl Spool {
    /// Open (or create) the spool at `path` and read back every intact frame,
    /// oldest first. A torn or corrupt tail is cut off. `sync`: flush each
    /// append to the disk (`fdatasync`), so a power cut keeps it too; without
    /// it an append survives a crash of the process, not of the machine.
    pub fn open(path: &Path, sync: bool) -> Result<(Self, Vec<Frame>)> {
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("create the spool folder {}", dir.display()))?;
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .with_context(|| format!("open spool {}", path.display()))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .with_context(|| format!("read spool {}", path.display()))?;

        let id = match parse_header(&bytes) {
            Some(id) => id,
            None => {
                if !bytes.is_empty() {
                    tracing::warn!(
                        "Spool {} has no valid header; starting it again ({} bytes discarded)",
                        path.display(),
                        bytes.len()
                    );
                }
                let id = new_id();
                write_header(&mut file, &id)?;
                file.sync_all().ok();
                let spool = Self {
                    path: path.to_path_buf(),
                    file,
                    id,
                    next_seq: 1,
                    len: HEADER_LEN,
                    sync,
                };
                return Ok((spool, Vec::new()));
            }
        };

        let (frames, good_len) = parse_frames(&bytes[HEADER_LEN as usize..]);
        let good_len = HEADER_LEN + good_len as u64;
        if good_len < bytes.len() as u64 {
            tracing::warn!(
                "Spool {}: cut off {} bytes of a frame left unfinished by a crash",
                path.display(),
                bytes.len() as u64 - good_len
            );
            file.set_len(good_len)
                .context("cut the spool's torn tail")?;
            file.sync_all().ok();
        }
        file.seek(SeekFrom::Start(good_len))?;
        let next_seq = frames.last().map_or(1, |f| f.seq + 1);
        let spool = Self {
            path: path.to_path_buf(),
            file,
            id,
            next_seq,
            len: good_len,
            sync,
        };
        Ok((spool, frames))
    }

    /// This spool's id; delivery marks are kept under it.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Bytes in the file, header included.
    pub fn file_len(&self) -> u64 {
        self.len
    }

    /// The next frame's sequence number.
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Never hand out a sequence number at or below `delivered`: the file may
    /// have been emptied after those frames were delivered.
    pub fn skip_past(&mut self, delivered: u64) {
        self.next_seq = self.next_seq.max(delivered + 1);
    }

    /// Append one frame and return its sequence number.
    pub fn append(&mut self, payload: &[u8]) -> Result<u64> {
        if payload.len() > MAX_FRAME_BYTES {
            bail!("spool frame of {} bytes is too large", payload.len());
        }
        let seq = self.next_seq;
        let frame = encode_frame(seq, payload);
        if let Err(e) = self.file.write_all(&frame) {
            // Leave no half frame behind for the next append to follow.
            let _ = self.file.set_len(self.len);
            let _ = self.file.seek(SeekFrom::Start(self.len));
            return Err(e).context("append to the spool");
        }
        if self.sync {
            self.file.sync_data().context("sync the spool")?;
        }
        self.len += frame.len() as u64;
        self.next_seq += 1;
        Ok(seq)
    }

    /// Drop every frame (all were delivered). Sequence numbers keep counting.
    /// Not synced: frames that come back after a crash are delivered ones,
    /// which the owner's mark skips.
    pub fn reset(&mut self) -> Result<()> {
        if self.len == HEADER_LEN {
            return Ok(());
        }
        self.file.set_len(HEADER_LEN).context("empty the spool")?;
        self.file.seek(SeekFrom::Start(HEADER_LEN))?;
        self.len = HEADER_LEN;
        Ok(())
    }

    /// Replace the file's frames with `frames` (the ones still pending), through
    /// a temporary file and a rename so a crash keeps either the old or the new.
    pub fn rewrite<'a>(&mut self, frames: impl IntoIterator<Item = (u64, &'a [u8])>) -> Result<()> {
        let tmp = self.path.with_extension("spool-tmp");
        let mut out = File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        write_header(&mut out, &self.id)?;
        let mut len = HEADER_LEN;
        let mut buf = Vec::new();
        for (seq, payload) in frames {
            buf.clear();
            buf.extend_from_slice(&encode_frame(seq, payload));
            out.write_all(&buf)?;
            len += buf.len() as u64;
        }
        out.sync_all()?;
        drop(out);
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("replace {}", self.path.display()))?;
        if let Some(dir) = self.path.parent()
            && let Ok(d) = File::open(if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            })
        {
            let _ = d.sync_all();
        }
        let mut file = OpenOptions::new().read(true).write(true).open(&self.path)?;
        file.seek(SeekFrom::Start(len))?;
        self.file = file;
        self.len = len;
        Ok(())
    }
}

fn new_id() -> String {
    let bytes: [u8; 16] = rand::random();
    hex::encode(bytes)
}

fn write_header(file: &mut File, id: &str) -> Result<()> {
    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(MAGIC)?;
    file.write_all(id.as_bytes())?;
    file.write_all(b"\n")?;
    Ok(())
}

fn parse_header(bytes: &[u8]) -> Option<String> {
    if bytes.len() < HEADER_LEN as usize || &bytes[..8] != MAGIC || bytes[40] != b'\n' {
        return None;
    }
    let id = std::str::from_utf8(&bytes[8..40]).ok()?;
    id.bytes()
        .all(|b| b.is_ascii_hexdigit())
        .then(|| id.to_string())
}

fn checksum(seq: u64, payload: &[u8]) -> u32 {
    let mut h = crc32fast::Hasher::new();
    h.update(&seq.to_le_bytes());
    h.update(payload);
    h.finalize()
}

fn encode_frame(seq: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(FRAME_HEAD + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&checksum(seq, payload).to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// The intact frames at the start of `bytes`, and how many bytes they cover.
fn parse_frames(bytes: &[u8]) -> (Vec<Frame>, usize) {
    let mut frames = Vec::new();
    let mut at = 0usize;
    let mut last_seq = 0u64;
    while bytes.len() - at >= FRAME_HEAD {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let crc = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap());
        let seq = u64::from_le_bytes(bytes[at + 8..at + 16].try_into().unwrap());
        if len > MAX_FRAME_BYTES || bytes.len() - at - FRAME_HEAD < len || seq <= last_seq {
            break;
        }
        let payload = &bytes[at + FRAME_HEAD..at + FRAME_HEAD + len];
        if checksum(seq, payload) != crc {
            break;
        }
        frames.push(Frame {
            seq,
            payload: payload.to_vec(),
        });
        last_seq = seq;
        at += FRAME_HEAD + len;
    }
    (frames, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payloads(frames: &[Frame]) -> Vec<(u64, &[u8])> {
        frames
            .iter()
            .map(|f| (f.seq, f.payload.as_slice()))
            .collect()
    }

    #[test]
    fn frames_come_back_in_order_after_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.spool");
        let (mut s, frames) = Spool::open(&path, true).unwrap();
        assert!(frames.is_empty());
        let id = s.id().to_string();
        assert_eq!(s.append(b"one").unwrap(), 1);
        assert_eq!(s.append(b"two").unwrap(), 2);
        drop(s);
        let (s, frames) = Spool::open(&path, true).unwrap();
        assert_eq!(s.id(), id, "the id survives a reopen");
        assert_eq!(payloads(&frames), vec![(1, &b"one"[..]), (2, &b"two"[..])]);
        assert_eq!(s.next_seq(), 3);
    }

    #[test]
    fn a_torn_tail_is_cut_off_and_appends_continue_after_the_last_good_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.spool");
        let (mut s, _) = Spool::open(&path, false).unwrap();
        s.append(b"kept").unwrap();
        s.append(b"torn").unwrap();
        let full = s.file_len();
        drop(s);
        // A crash in the middle of the second frame.
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        f.set_len(full - 2).unwrap();
        drop(f);
        let (mut s, frames) = Spool::open(&path, false).unwrap();
        assert_eq!(payloads(&frames), vec![(1, &b"kept"[..])]);
        assert_eq!(s.append(b"next").unwrap(), 2);
        drop(s);
        let (_, frames) = Spool::open(&path, false).unwrap();
        assert_eq!(
            payloads(&frames),
            vec![(1, &b"kept"[..]), (2, &b"next"[..])]
        );
    }

    #[test]
    fn a_corrupt_frame_ends_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.spool");
        let (mut s, _) = Spool::open(&path, false).unwrap();
        s.append(b"good").unwrap();
        s.append(b"flip").unwrap();
        s.append(b"after").unwrap();
        drop(s);
        let mut bytes = std::fs::read(&path).unwrap();
        let second = HEADER_LEN as usize + FRAME_HEAD + 4 + FRAME_HEAD;
        bytes[second] ^= 0xff;
        std::fs::write(&path, &bytes).unwrap();
        let (_, frames) = Spool::open(&path, false).unwrap();
        assert_eq!(payloads(&frames), vec![(1, &b"good"[..])]);
    }

    #[test]
    fn reset_and_rewrite_keep_the_id_and_the_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.spool");
        let (mut s, _) = Spool::open(&path, false).unwrap();
        let id = s.id().to_string();
        for p in [b"a", b"b", b"c"] {
            s.append(p).unwrap();
        }
        s.rewrite([(3u64, &b"c"[..])]).unwrap();
        assert_eq!(s.append(b"d").unwrap(), 4);
        drop(s);
        let (mut s, frames) = Spool::open(&path, false).unwrap();
        assert_eq!(s.id(), id);
        assert_eq!(payloads(&frames), vec![(3, &b"c"[..]), (4, &b"d"[..])]);
        s.reset().unwrap();
        assert_eq!(s.file_len(), HEADER_LEN);
        drop(s);
        let (mut s, frames) = Spool::open(&path, false).unwrap();
        assert!(frames.is_empty());
        // An emptied file forgets its last number; the owner's mark restores it.
        s.skip_past(4);
        assert_eq!(s.append(b"e").unwrap(), 5);
    }

    #[test]
    fn a_file_without_a_header_starts_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.spool");
        std::fs::write(&path, b"garbage").unwrap();
        let (mut s, frames) = Spool::open(&path, false).unwrap();
        assert!(frames.is_empty());
        assert_eq!(s.append(b"x").unwrap(), 1);
    }
}
