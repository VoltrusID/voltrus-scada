use std::time::Duration;

use anyhow::{Context, Result};
use tokio_modbus::client::tcp;
use tokio_modbus::prelude::*;

use crate::models::*;

use super::types::combine_u16;

/// How long to wait for the connection, and for each answer.
#[cfg(not(test))]
const TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(test)]
const TIMEOUT: Duration = Duration::from_millis(300);

/// Registers asked for at once.
const BATCH: u32 = 20;

/// Give up after this many timeouts when the device never answered anything:
/// the port is open, but no device replies there (a wrong unit ID, mostly).
const MAX_SILENT_READS: u32 = 2;

/// The first reference number of a register area in the 5-digit convention:
/// a [`ScannedRegister::address`] is the 0-based offset plus this, wrapping
/// for offsets that have no 5-digit reference.
pub fn reference_base(register_area: &str) -> u16 {
    match register_area {
        "input" => 30001,
        "coil" => 1,
        "discrete" => 10001,
        _ => 40001,
    }
}

/// What one read request came to.
enum Read {
    Words(Vec<u16>),
    /// The device answered that it will not read these.
    Refused,
    TimedOut,
    Failed(tokio_modbus::Error),
}

async fn read(ctx: &mut client::Context, area: &str, addr: u16, count: u16) -> Read {
    let bits = |bits: Vec<bool>| bits.into_iter().map(u16::from).collect::<Vec<u16>>();
    let request = async {
        match area {
            "input" => ctx.read_input_registers(addr, count).await,
            "coil" => ctx.read_coils(addr, count).await.map(|r| r.map(bits)),
            "discrete" => ctx
                .read_discrete_inputs(addr, count)
                .await
                .map(|r| r.map(bits)),
            _ => ctx.read_holding_registers(addr, count).await,
        }
    };
    match tokio::time::timeout(TIMEOUT, request).await {
        Ok(Ok(Ok(words))) => Read::Words(words),
        Ok(Ok(Err(_))) => Read::Refused,
        Ok(Err(e)) => Read::Failed(e),
        Err(_) => Read::TimedOut,
    }
}

/// Read the offsets `start_addr..=end_addr` twice and guess what they hold.
/// An error when the device cannot be reached or never answers; a range it
/// refuses to read comes back as unreadable registers.
#[allow(clippy::too_many_arguments)]
pub async fn scan_registers(
    ip: &str,
    port: u16,
    unit_id: u8,
    start_addr: u16,
    end_addr: u16,
    endianness: &Endianness,
    register_area: &str,
    scan_delay_ms: u64,
) -> Result<Vec<ScannedRegister>> {
    anyhow::ensure!(
        start_addr <= end_addr,
        "The end address comes before the start"
    );
    let addr = format!("{}:{}", ip, port);
    let socket_addr: std::net::SocketAddr = addr.parse().context("Invalid address")?;
    let mut ctx = tokio::time::timeout(TIMEOUT, tcp::connect_slave(socket_addr, Slave(unit_id)))
        .await
        .context("Modbus connection timed out")?
        .context("Modbus connection failed")?;

    let mut results: Vec<ScannedRegister> = (start_addr..=end_addr)
        .map(|address| ScannedRegister {
            address,
            raw_value: None,
            raw_value2: None,
            changed: false,
            readable: false,
            likely_type: "uint16".to_string(),
            interpreted_value: None,
        })
        .collect();

    // First pass: read in batches. A batch that fails stays unreadable.
    let mut answered = false;
    let mut silent = 0;
    for batch in results.chunks_mut(BATCH as usize) {
        match read(
            &mut ctx,
            register_area,
            batch[0].address,
            batch.len() as u16,
        )
        .await
        {
            Read::Words(words) => {
                answered = true;
                for (r, value) in batch.iter_mut().zip(words) {
                    r.raw_value = Some(value);
                    r.readable = true;
                }
            }
            Read::Refused => answered = true,
            Read::TimedOut if !answered => {
                silent += 1;
                anyhow::ensure!(
                    silent < MAX_SILENT_READS,
                    "The device accepted the connection but does not answer Modbus requests"
                );
            }
            Read::Failed(e) if !answered => {
                return Err(e).context("The device closed the connection without an answer");
            }
            Read::TimedOut | Read::Failed(_) => {}
        }
    }

    // Wait and second pass to detect changes
    tokio::time::sleep(Duration::from_millis(scan_delay_ms)).await;
    for batch in results.chunks_mut(BATCH as usize) {
        if !batch.iter().any(|r| r.readable) {
            continue;
        }
        if let Read::Words(words) = read(
            &mut ctx,
            register_area,
            batch[0].address,
            batch.len() as u16,
        )
        .await
        {
            for (r, value) in batch.iter_mut().zip(words).filter(|(r, _)| r.readable) {
                r.raw_value2 = Some(value);
                r.changed = r.raw_value != Some(value);
            }
        }
    }

    if matches!(register_area, "coil" | "discrete") {
        // Single bits: just 0 or 1
        for r in &mut results {
            r.interpreted_value = r.raw_value.map(f64::from);
        }
    } else {
        guess_types(&mut results, endianness);
    }

    // Convert to 5-digit convention and filter out "lo" registers
    let base = reference_base(register_area);
    Ok(results
        .into_iter()
        .filter(|r| !r.likely_type.ends_with("_lo"))
        .map(|mut r| {
            r.address = r.address.wrapping_add(base);
            r
        })
        .collect())
}

/// Guess each register's type from its value: a pair that reads as a float or
/// an integer of a plausible size is one 32-bit value (its second register is
/// marked `_lo`), anything else a 16-bit one.
fn guess_types(results: &mut [ScannedRegister], endianness: &Endianness) {
    let words: Vec<Option<u16>> = results
        .iter()
        .map(|r| r.raw_value.filter(|_| r.readable))
        .collect();
    let float_at = |i: usize| -> Option<f32> {
        let (a, b) = (words.get(i).copied()??, words.get(i + 1).copied()??);
        let f = f32::from_bits(combine_u16(a, b, endianness));
        (f.is_finite() && f.abs() > 0.001 && f.abs() < 1_000_000.0).then_some(f)
    };
    // Two zeros say nothing about a pair, and a small number followed by a
    // zero is that number, not 65536 times it.
    let int_at = |i: usize| -> Option<i32> {
        let (a, b) = (words.get(i).copied()??, words.get(i + 1).copied()??);
        let v = combine_u16(a, b, endianness) as i32;
        (v & 0xFFFF != 0 && v.unsigned_abs() < 1_000_000).then_some(v)
    };
    let mut i = 0;
    while i < results.len() {
        let Some(word) = words[i] else {
            i += 1;
            continue;
        };
        // A zero in front of a float is not the upper half of an integer.
        let pair = if let Some(f) = float_at(i) {
            Some(("float32", f64::from(f)))
        } else if word == 0 && float_at(i + 1).is_some() {
            None
        } else {
            int_at(i).map(|v| ("int32", f64::from(v)))
        };
        if let Some((kind, value)) = pair {
            results[i].likely_type = kind.to_string();
            results[i].interpreted_value = Some(value);
            results[i + 1].likely_type = format!("{kind}_lo");
            i += 2;
            continue;
        }
        let signed = word as i16;
        let (kind, value) = if signed < 0 {
            ("int16", f64::from(signed))
        } else {
            ("uint16", f64::from(word))
        };
        results[i].likely_type = kind.to_string();
        results[i].interpreted_value = Some(value);
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guess(words: &[u16]) -> Vec<(usize, String, f64)> {
        let mut regs: Vec<ScannedRegister> = words
            .iter()
            .enumerate()
            .map(|(i, w)| ScannedRegister {
                address: i as u16,
                raw_value: Some(*w),
                raw_value2: Some(*w),
                changed: false,
                readable: true,
                likely_type: "uint16".into(),
                interpreted_value: None,
            })
            .collect();
        guess_types(&mut regs, &Endianness::Big);
        regs.iter()
            .enumerate()
            .filter(|(_, r)| !r.likely_type.ends_with("_lo"))
            .filter(|(_, r)| r.interpreted_value != Some(0.0))
            .map(|(i, r)| (i, r.likely_type.clone(), r.interpreted_value.unwrap()))
            .collect()
    }

    #[test]
    fn values_behind_zeros_are_not_read_misaligned() {
        // 50.0 as a float is 0x4248_0000.
        for zeros in 0..4 {
            let mut words = vec![0; zeros];
            words.extend([0x4248, 0, 0, 0]);
            assert_eq!(guess(&words), [(zeros, "float32".into(), 50.0)], "{zeros}");
        }
        assert_eq!(guess(&[0, 0, 1234, 0]), [(1, "int32".into(), 1234.0)]);
    }

    #[test]
    fn a_small_number_before_a_zero_is_16_bit() {
        assert_eq!(guess(&[5, 0, 0]), [(0, "uint16".into(), 5.0)]);
        assert_eq!(guess(&[0xFFFE, 0]), [(0, "int16".into(), -2.0)]);
        assert_eq!(guess(&[0xFFFF, 0xFFFE]), [(0, "int32".into(), -2.0)]);
        // The largest negative 32-bit value has no positive counterpart.
        assert_eq!(guess(&[0x8000, 0]), [(0, "int16".into(), -32768.0)]);
    }

    #[test]
    fn the_reference_base_gives_every_offset_back() {
        for offset in [0u16, 499, 30769, 65535] {
            let address = offset.wrapping_add(reference_base("holding"));
            assert_eq!(address.wrapping_sub(reference_base("holding")), offset);
        }
    }
}
