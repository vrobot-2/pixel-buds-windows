//! Protobuf, Pigweed RPC and HDLC framing: only what the Buds need.

pub fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let low = (n & 0x7F) as u8;
        n >>= 7;
        out.push(low | if n != 0 { 0x80 } else { 0 });
        if n == 0 {
            break;
        }
    }
}

pub fn put_uint(out: &mut Vec<u8>, field: u32, value: u64) {
    put_varint(out, u64::from(field) << 3);
    put_varint(out, value);
}

pub fn put_bytes(out: &mut Vec<u8>, field: u32, value: &[u8]) {
    put_varint(out, u64::from(field) << 3 | 2);
    put_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

pub fn put_fixed32(out: &mut Vec<u8>, field: u32, value: u32) {
    put_varint(out, u64::from(field) << 3 | 5);
    out.extend_from_slice(&value.to_le_bytes());
}

#[derive(Debug, Clone, Copy)]
pub enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

fn take_varint(buf: &mut &[u8]) -> Option<u64> {
    let mut n = 0u64;
    for shift in (0..64).step_by(7) {
        let (&b, rest) = buf.split_first()?;
        *buf = rest;
        n |= u64::from(b & 0x7F) << shift;
        if b & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

/// Walks the fields of a message; stops quietly at anything malformed.
pub fn fields(mut buf: &[u8]) -> impl Iterator<Item = (u32, Value<'_>)> {
    std::iter::from_fn(move || {
        let key = take_varint(&mut buf)?;
        let value = match key & 7 {
            0 => Value::Int(take_varint(&mut buf)?),
            wire @ (1 | 2 | 5) => {
                let len = match wire {
                    1 => 8,
                    5 => 4,
                    _ => usize::try_from(take_varint(&mut buf)?).ok()?,
                };
                if len > buf.len() {
                    return None;
                }
                let (head, tail) = buf.split_at(len);
                buf = tail;
                Value::Bytes(head)
            }
            _ => return None,
        };
        Some(((key >> 3) as u32, value))
    })
}

pub fn int(buf: &[u8], field: u32) -> u64 {
    fields(buf)
        .find_map(|(f, v)| match v {
            Value::Int(n) if f == field => Some(n),
            _ => None,
        })
        .unwrap_or(0)
}

pub fn bytes(buf: &[u8], field: u32) -> Option<&[u8]> {
    fields(buf).find_map(|(f, v)| match v {
        Value::Bytes(b) if f == field => Some(b),
        _ => None,
    })
}

/// Pigweed's 65599 name hash, used for service and method ids.
pub fn name_hash(name: &str) -> u32 {
    let mut hash = name.len() as u32;
    let mut coefficient = 65599u32;
    for b in name.bytes() {
        hash = hash.wrapping_add(coefficient.wrapping_mul(u32::from(b)));
        coefficient = coefficient.wrapping_mul(65599);
    }
    hash
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

pub fn frame(source: u8, target: u8, packet: &[u8]) -> Vec<u8> {
    let mut address = u64::from(source & 15) << 6 | u64::from(target & 15) << 10;
    let mut body = Vec::with_capacity(packet.len() + 8);
    loop {
        let low = (address & 0x7F) as u8;
        address >>= 7;
        body.push(low << 1 | u8::from(address == 0));
        if address == 0 {
            break;
        }
    }
    body.push(0x03);
    body.extend_from_slice(packet);
    let crc = crc32(&body);
    body.extend_from_slice(&crc.to_le_bytes());

    let mut out = vec![0x7E];
    for b in body {
        match b {
            0x7E | 0x7D => out.extend_from_slice(&[0x7D, b ^ 0x20]),
            _ => out.push(b),
        }
    }
    out.push(0x7E);
    out
}

/// Turns a byte stream back into RPC packets, dropping anything with a bad checksum.
#[derive(Default)]
pub struct Deframer {
    frame: Vec<u8>,
    escaped: bool,
}

impl Deframer {
    pub fn push(&mut self, byte: u8) -> Option<Vec<u8>> {
        match byte {
            0x7E => {
                self.escaped = false;
                let frame = std::mem::take(&mut self.frame);
                if frame.len() < 7 {
                    return None;
                }
                let (body, sum) = frame.split_at(frame.len() - 4);
                if crc32(body).to_le_bytes() != sum {
                    return None;
                }
                let control = body.iter().position(|b| b & 1 == 1)? + 1;
                body.get(control + 1..).map(<[u8]>::to_vec)
            }
            0x7D => {
                self.escaped = true;
                None
            }
            _ => {
                // A runaway frame means we lost sync; drop it rather than grow.
                if self.frame.len() > 16 * 1024 {
                    self.frame.clear();
                }
                self.frame.push(if self.escaped { byte ^ 0x20 } else { byte });
                self.escaped = false;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_a_round_trip_with_escapes() {
        let packet = [1, 0x7E, 0x7D, 2, 3];
        let mut d = Deframer::default();
        let got = frame(10, 3, &packet).iter().find_map(|&b| d.push(b));
        assert_eq!(got.as_deref(), Some(&packet[..]));
    }

    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn corrupted_frame_is_dropped() {
        let mut bytes = frame(10, 3, &[1, 2, 3]);
        bytes[4] ^= 1;
        let mut d = Deframer::default();
        assert!(bytes.iter().find_map(|&b| d.push(b)).is_none());
    }

    #[test]
    fn truncated_message_does_not_panic() {
        assert_eq!(fields(&[0x12, 0x50, 1]).count(), 0);
    }
}
