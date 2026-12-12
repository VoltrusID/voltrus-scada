//! The few MQTT 3.1.1 packets a publisher needs: CONNECT, CONNACK, PUBLISH
//! (QoS 0 and 1), PUBACK, PINGREQ, PINGRESP and DISCONNECT.

use anyhow::{Result, bail};

pub const CONNACK: u8 = 0x20;
pub const PUBACK: u8 = 0x40;
pub const PINGRESP: u8 = 0xD0;

fn put_len(out: &mut Vec<u8>, mut len: usize) {
    loop {
        let mut byte = (len % 128) as u8;
        len /= 128;
        if len > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if len == 0 {
            break;
        }
    }
}

fn put_str(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s);
}

fn finish(kind: u8, body: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(kind);
    put_len(&mut out, body.len());
    out.extend_from_slice(&body);
    out
}

pub fn connect(
    client_id: &str,
    keep_alive_secs: u16,
    username: Option<&str>,
    password: Option<&str>,
) -> Vec<u8> {
    let mut body = Vec::new();
    put_str(&mut body, b"MQTT");
    body.push(4); // protocol level 3.1.1
    let mut flags = 0x02; // clean session
    if username.is_some() {
        flags |= 0x80;
    }
    if password.is_some() {
        flags |= 0x40;
    }
    body.push(flags);
    body.extend_from_slice(&keep_alive_secs.to_be_bytes());
    put_str(&mut body, client_id.as_bytes());
    if let Some(u) = username {
        put_str(&mut body, u.as_bytes());
    }
    if let Some(p) = password {
        put_str(&mut body, p.as_bytes());
    }
    finish(0x10, body)
}

pub fn publish(topic: &str, payload: &[u8], qos1_pkid: Option<u16>, retain: bool) -> Vec<u8> {
    let mut body = Vec::with_capacity(topic.len() + payload.len() + 4);
    put_str(&mut body, topic.as_bytes());
    let mut kind = 0x30;
    if let Some(pkid) = qos1_pkid {
        kind |= 0x02;
        body.extend_from_slice(&pkid.to_be_bytes());
    }
    if retain {
        kind |= 0x01;
    }
    body.extend_from_slice(payload);
    finish(kind, body)
}

pub fn pingreq() -> Vec<u8> {
    vec![0xC0, 0x00]
}

pub fn disconnect() -> Vec<u8> {
    vec![0xE0, 0x00]
}

/// One packet read from the broker: its type byte and body.
#[derive(Debug, PartialEq, Eq)]
pub struct Packet {
    pub kind: u8,
    pub body: Vec<u8>,
}

impl Packet {
    /// The packet id of a PUBACK.
    pub fn pkid(&self) -> Option<u16> {
        (self.body.len() >= 2).then(|| u16::from_be_bytes([self.body[0], self.body[1]]))
    }
}

/// Take one whole packet off the front of `buf`, if it holds one.
pub fn parse(buf: &mut Vec<u8>) -> Result<Option<Packet>> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let mut len = 0usize;
    let mut mult = 1usize;
    let mut at = 1;
    loop {
        if at >= buf.len() {
            return Ok(None);
        }
        if at > 4 {
            bail!("malformed remaining length from the broker");
        }
        let b = buf[at];
        len += (b & 0x7f) as usize * mult;
        mult *= 128;
        at += 1;
        if b & 0x80 == 0 {
            break;
        }
    }
    if buf.len() < at + len {
        return Ok(None);
    }
    let kind = buf[0] & 0xF0;
    let body = buf[at..at + len].to_vec();
    buf.drain(..at + len);
    Ok(Some(Packet { kind, body }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_length_round_trips_over_the_one_byte_limit() {
        let payload = vec![7u8; 300];
        let mut p = publish("a/b", &payload, Some(9), true);
        assert_eq!(p[0], 0x33);
        // 2 + 3 (topic) + 2 (pkid) + 300 = 307 = 0xB3 0x02
        assert_eq!(&p[1..3], &[0xB3, 0x02]);
        let got = parse(&mut p).unwrap().unwrap();
        assert_eq!(got.kind, 0x30);
        assert_eq!(&got.body[..5], &[0, 3, b'a', b'/', b'b']);
        assert!(p.is_empty());
    }

    #[test]
    fn a_partial_packet_waits_for_the_rest() {
        let mut buf = vec![PUBACK, 0x02, 0x00];
        assert_eq!(parse(&mut buf).unwrap(), None);
        buf.push(0x05);
        let p = parse(&mut buf).unwrap().unwrap();
        assert_eq!(p.kind, PUBACK);
        assert_eq!(p.pkid(), Some(5));
    }

    #[test]
    fn connect_carries_the_credentials() {
        let p = connect("voltrus", 30, Some("u"), Some("p"));
        assert_eq!(p[0], 0x10);
        assert_eq!(p[9], 0xC2, "user, password, clean session");
        assert!(p.ends_with(&[0, 1, b'u', 0, 1, b'p']));
    }
}
