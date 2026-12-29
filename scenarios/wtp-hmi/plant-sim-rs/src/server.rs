//! The three wire protocols the simulator serves: Modbus TCP (the WTP, the vertical sites, the Victron GX unit IDs and
//! the Mitsubishi labeller), S7comm for the two Siemens PLCs, and EtherNet/IP (CIP Read Tag) for the Omron capper.
//! Malformed requests close the connection, as an uncaught exception did in the original Python server (the golden fixtures pin this).

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::line::{CipType, S7Layout, S7Type};
use crate::plant::{Plant, TAGS};
use crate::util::{randint, round_int};

pub type Shared = Arc<Mutex<Plant>>;

// ── Modbus TCP ──

/// Answer one Modbus PDU. None = the original Python handler raised (short or bad PDU): close the connection.
pub fn handle_pdu(plant: &mut Plant, pdu: &[u8], unit: u8) -> Option<Vec<u8>> {
    let fc = *pdu.first()?;
    let u16at = |i: usize| -> Option<u16> { Some(u16::from_be_bytes([*pdu.get(i)?, *pdu.get(i + 1)?])) };
    match fc {
        3 | 4 => {
            let (addr, qty) = (u16at(1)?, u16at(3)?);
            let data = if (1..=125).contains(&qty) { plant.read(addr, qty, unit) } else { None };
            Some(match data {
                None => vec![fc | 0x80, 2],
                Some(words) => {
                    let mut out = vec![fc, (qty * 2) as u8];
                    for w in words {
                        out.extend_from_slice(&w.to_be_bytes());
                    }
                    out
                }
            })
        }
        6 => {
            let (addr, word) = (u16at(1)?, u16at(3)?);
            let idx = (addr / 2) as usize;
            if idx >= TAGS.len() {
                return Some(vec![fc | 0x80, 2]);
            }
            plant.write(idx, word as f64);
            Some(pdu[..5].to_vec())
        }
        16 => {
            let (addr, qty) = (u16at(1)?, u16at(3)?);
            pdu.get(5)?;
            let mut words = Vec::with_capacity(qty as usize);
            for i in 0..qty as usize {
                words.push(u16at(6 + 2 * i)?);
            }
            if addr % 2 == 0 && qty >= 2 && ((addr / 2) as usize) < TAGS.len() {
                let mut i = 0;
                while i + 1 < qty as usize {
                    let idx = (addr / 2) as usize + i / 2;
                    if idx >= TAGS.len() {
                        return None; // IndexError in Python, after the earlier writes
                    }
                    let val = f32::from_bits(((words[i] as u32) << 16) | words[i + 1] as u32);
                    plant.write(idx, val as f64);
                    i += 2;
                }
            } else {
                return Some(vec![fc | 0x80, 2]);
            }
            Some(pdu[..5].to_vec())
        }
        _ => Some(vec![fc | 0x80, 1]),
    }
}

async fn modbus_conn(plant: Shared, mut s: TcpStream) -> std::io::Result<()> {
    let mut head = [0u8; 7];
    loop {
        s.read_exact(&mut head).await?;
        let tid = u16::from_be_bytes([head[0], head[1]]);
        let pid = u16::from_be_bytes([head[2], head[3]]);
        let length = u16::from_be_bytes([head[4], head[5]]) as usize;
        let uid = head[6];
        if length == 0 {
            return Ok(());
        }
        let mut pdu = vec![0u8; length - 1];
        s.read_exact(&mut pdu).await?;
        let resp = { handle_pdu(&mut plant.lock().unwrap(), &pdu, uid) };
        let Some(resp) = resp else { return Ok(()) };
        let mut out = Vec::with_capacity(7 + resp.len());
        out.extend_from_slice(&tid.to_be_bytes());
        out.extend_from_slice(&pid.to_be_bytes());
        out.extend_from_slice(&((resp.len() + 1) as u16).to_be_bytes());
        out.push(uid);
        out.extend_from_slice(&resp);
        s.write_all(&out).await?;
    }
}

// ── S7comm ──

/// line.s7_area_bytes: 256-byte DB images. None = a value that `struct.pack` would refuse (INT out of range).
pub fn s7_area_bytes(layout: &S7Layout, plant: &Plant) -> Option<Vec<(u16, Vec<u8>)>> {
    let v = &plant.line.v;
    let mut dbs = Vec::new();
    for (db, items) in layout {
        let mut data = vec![0u8; 256];
        for (key, t) in items {
            let x = v.g(key);
            match *t {
                S7Type::Bool { byte, bit } => {
                    if x > 0.5 {
                        data[byte] |= 1 << bit;
                    }
                }
                S7Type::Int(off) => {
                    let r = round_int(x);
                    let r = i16::try_from(r).ok()?;
                    data[off..off + 2].copy_from_slice(&r.to_be_bytes());
                }
                S7Type::Dint(off) => {
                    let r = i32::try_from(x.trunc() as i64).ok()?;
                    data[off..off + 4].copy_from_slice(&r.to_be_bytes());
                }
                S7Type::Real(off) => data[off..off + 4].copy_from_slice(&(x as f32).to_be_bytes()),
            }
        }
        dbs.push((*db, data));
    }
    Some(dbs)
}

fn s7_ack(rf: u16, params: &[u8], data: &[u8], err: u16) -> Vec<u8> {
    let mut out = vec![0x32, 3, 0, 0];
    out.extend_from_slice(&rf.to_be_bytes());
    out.extend_from_slice(&(params.len() as u16).to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(&err.to_be_bytes());
    out.extend_from_slice(params);
    out.extend_from_slice(data);
    out
}

/// Answer one S7 PDU (the part after the COTP header). None = drop the request (Python `continue`); Err = close.
pub fn s7_handle(plant: &Plant, layout: &S7Layout, pdu_size: u16, s7: &[u8]) -> Result<Option<Vec<u8>>, ()> {
    if s7.len() < 12 || s7[0] != 0x32 || s7[1] != 1 {
        return Ok(None);
    }
    let rf = u16::from_be_bytes([s7[4], s7[5]]);
    let func = s7[10];
    let at = |i: usize| s7.get(i).copied().ok_or(());
    Ok(Some(match func {
        0xF0 => {
            let mut p = vec![0xF0, 0, 0, 1, 0, 1];
            p.extend_from_slice(&pdu_size.to_be_bytes());
            s7_ack(rf, &p, &[], 0)
        }
        0x04 => {
            let dbs = s7_area_bytes(layout, plant).ok_or(())?;
            let count = s7[11];
            let mut pos = 12;
            let mut data = Vec::new();
            for i in 0..count {
                let ts = at(pos + 3)?;
                let num = u16::from_be_bytes([at(pos + 4)?, at(pos + 5)?]) as usize;
                let db = u16::from_be_bytes([at(pos + 6)?, at(pos + 7)?]);
                let area = at(pos + 8)?;
                let bits = u32::from_be_bytes([0, at(pos + 9)?, at(pos + 10)?, at(pos + 11)?]) as usize;
                pos += 12;
                let unit = match ts {
                    0x04 | 0x05 => 2,
                    0x06..=0x08 => 4,
                    _ => 1,
                };
                let size = unit * num;
                let area_bytes = if area == 0x84 { dbs.iter().find(|d| d.0 == db).map(|d| &d.1) } else { None };
                let start = bits / 8;
                let Some(area_bytes) = area_bytes.filter(|a| start + size <= a.len()) else {
                    data.extend_from_slice(&[0x0a, 0, 0, 0]);
                    continue;
                };
                let mut chunk = area_bytes[start..start + size].to_vec();
                if ts == 0x01 {
                    let c0 = *chunk.first().ok_or(())?;
                    chunk = vec![(c0 >> (bits % 8)) & 1];
                    data.extend_from_slice(&[0xff, 0x03, 0, 1]);
                } else if ts == 0x08 {
                    data.extend_from_slice(&[0xff, 0x07]);
                    data.extend_from_slice(&(chunk.len() as u16).to_be_bytes());
                } else {
                    data.extend_from_slice(&[0xff, 0x04]);
                    data.extend_from_slice(&((chunk.len() * 8) as u16).to_be_bytes());
                }
                data.extend_from_slice(&chunk);
                if chunk.len() % 2 == 1 && i + 1 < count {
                    data.push(0);
                }
            }
            s7_ack(rf, &[0x04, count], &data, 0)
        }
        f => s7_ack(rf, &[f, 0], &[], 0x8104),
    }))
}

async fn s7_conn(plant: Shared, layout: Arc<S7Layout>, pdu_size: u16, mut s: TcpStream) -> std::io::Result<()> {
    async fn tpkt(s: &mut TcpStream) -> std::io::Result<Vec<u8>> {
        let mut head = [0u8; 4];
        s.read_exact(&mut head).await?;
        let len = (u16::from_be_bytes([head[2], head[3]]) as usize).checked_sub(4).ok_or(std::io::ErrorKind::InvalidData)?;
        let mut body = vec![0u8; len];
        s.read_exact(&mut body).await?;
        Ok(body)
    }
    let cr = tpkt(&mut s).await?;
    if cr.get(1) != Some(&0xE0) {
        return Ok(());
    }
    s.write_all(&[3, 0, 0, 11, 6, 0xD0, 0, 1, 0, 1, 0]).await?;
    loop {
        let pkt = tpkt(&mut s).await?;
        let Some(&hl) = pkt.first() else { return Ok(()) };
        let s7 = pkt.get(hl as usize + 1..).unwrap_or(&[]);
        let resp = { s7_handle(&plant.lock().unwrap(), &layout, pdu_size, s7) };
        match resp {
            Err(()) => return Ok(()),
            Ok(None) => continue,
            Ok(Some(body)) => {
                let mut out = vec![3, 0];
                out.extend_from_slice(&((7 + body.len()) as u16).to_be_bytes());
                out.extend_from_slice(&[0x02, 0xf0, 0x80]);
                out.extend_from_slice(&body);
                s.write_all(&out).await?;
            }
        }
    }
}

// ── EtherNet/IP ──

pub fn cip_read(plant: &Plant, tags: &[(String, String, CipType)], cip: &[u8]) -> Result<Vec<u8>, ()> {
    let svc = cip.first().copied().unwrap_or(0);
    let mut resp = vec![svc | 0x80, 0, 0x08, 0];
    if svc == 0x4C && *cip.get(2).ok_or(())? == 0x91 {
        let n = *cip.get(3).ok_or(())? as usize;
        let raw_name = &cip[4.min(cip.len())..(4 + n).min(cip.len())];
        let name = String::from_utf8_lossy(raw_name);
        if let Some((_, key, t)) = tags.iter().find(|t| t.0 == name) {
            let val = plant.line.v.g(key);
            let (code, raw): (u16, Vec<u8>) = match t {
                CipType::Bool => (0xC1, vec![if val > 0.5 { 1 } else { 0 }]),
                CipType::Int => (0xC3, i16::try_from(val.trunc() as i64).map_err(|_| ())?.to_le_bytes().to_vec()),
                CipType::Dint => (0xC4, i32::try_from(val.trunc() as i64).map_err(|_| ())?.to_le_bytes().to_vec()),
                CipType::Real => (0xCA, (val as f32).to_le_bytes().to_vec()),
            };
            resp = vec![0xCC, 0, 0, 0];
            resp.extend_from_slice(&code.to_le_bytes());
            resp.extend_from_slice(&raw);
        } else {
            resp = vec![0xCC, 0, 0x05, 0];
        }
    }
    Ok(resp)
}

async fn enip_conn(plant: Shared, tags: Arc<Vec<(String, String, CipType)>>, mut s: TcpStream) -> std::io::Result<()> {
    let session = randint(1, 0x7FFF_FFFF);
    loop {
        let mut head = [0u8; 24];
        s.read_exact(&mut head).await?;
        let cmd = u16::from_le_bytes([head[0], head[1]]);
        let length = u16::from_le_bytes([head[2], head[3]]) as usize;
        let ctx: [u8; 8] = head[12..20].try_into().unwrap();
        let mut body = vec![0u8; length];
        s.read_exact(&mut body).await?;
        let payload: Vec<u8> = match cmd {
            0x65 => vec![1, 0, 0, 0],
            0x66 => return Ok(()),
            0x6F => {
                let le = |i: usize| -> Option<u16> { Some(u16::from_le_bytes([*body.get(i)?, *body.get(i + 1)?])) };
                let Some(items) = le(6) else { return Ok(()) };
                let mut pos = 8;
                let mut cip: &[u8] = &[];
                for _ in 0..items {
                    let (Some(typ), Some(ln)) = (le(pos), le(pos + 2)) else { return Ok(()) };
                    let ln = ln as usize;
                    if typ == 0xB2 {
                        cip = &body[(pos + 4).min(body.len())..(pos + 4 + ln).min(body.len())];
                    }
                    pos += 4 + ln;
                }
                let resp = { cip_read(&plant.lock().unwrap(), &tags, cip) };
                let Ok(resp) = resp else { return Ok(()) };
                let mut p = vec![0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0xB2, 0];
                p.extend_from_slice(&(resp.len() as u16).to_le_bytes());
                p.extend_from_slice(&resp);
                p
            }
            _ => Vec::new(),
        };
        let mut out = Vec::with_capacity(24 + payload.len());
        out.extend_from_slice(&cmd.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(&session.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&ctx);
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&payload);
        s.write_all(&out).await?;
    }
}

// ── Listeners ──

pub async fn serve_modbus(l: TcpListener, plant: Shared) {
    loop {
        if let Ok((s, _)) = l.accept().await {
            let p = plant.clone();
            tokio::spawn(async move { modbus_conn(p, s).await.ok() });
        }
    }
}

pub async fn serve_s7(l: TcpListener, plant: Shared, layout: S7Layout, pdu_size: u16) {
    let layout = Arc::new(layout);
    loop {
        if let Ok((s, _)) = l.accept().await {
            let (p, lay) = (plant.clone(), layout.clone());
            tokio::spawn(async move { s7_conn(p, lay, pdu_size, s).await.ok() });
        }
    }
}

pub async fn serve_enip(l: TcpListener, plant: Shared, tags: Vec<(String, String, CipType)>) {
    let tags = Arc::new(tags);
    loop {
        if let Ok((s, _)) = l.accept().await {
            let (p, t) = (plant.clone(), tags.clone());
            tokio::spawn(async move { enip_conn(p, t, s).await.ok() });
        }
    }
}
