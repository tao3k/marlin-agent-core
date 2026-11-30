// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Canonical MGV1 binary cursor, writer helpers, and pure-Rust SHA-256 primitives.

use super::types::GovernanceAdmissionError;

pub(super) fn put_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_be_bytes());
}

pub(super) fn put_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_be_bytes());
}

pub(super) fn put_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    put_u32(buf, bytes.len() as u32);
    buf.extend_from_slice(bytes);
}

pub(super) fn put_opt_str(buf: &mut Vec<u8>, opt: Option<&str>) {
    match opt {
        Some(s) => {
            buf.push(1);
            put_str(buf, s);
        }
        None => buf.push(0),
    }
}

pub(super) fn put_str_vec(buf: &mut Vec<u8>, items: &[String]) {
    put_str_iter(buf, items.len(), items.iter().map(String::as_str));
}

pub(super) fn put_str_iter<'a>(buf: &mut Vec<u8>, len: usize, iter: impl Iterator<Item = &'a str>) {
    put_u32(buf, len as u32);
    for s in iter {
        put_str(buf, s);
    }
}

pub(super) struct ByteCursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ByteCursor<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub(super) fn is_eof(&self) -> bool {
        self.pos == self.data.len()
    }

    pub(super) fn read_exact(&mut self, n: usize) -> Result<&'a [u8], GovernanceAdmissionError> {
        let end = self.pos.checked_add(n).ok_or_else(|| {
            GovernanceAdmissionError::CorruptDurableCheckpoint(
                "integer overflow in cursor".to_owned(),
            )
        })?;
        if end > self.data.len() {
            return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(
                "unexpected EOF in durable checkpoint".to_owned(),
            ));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub(super) fn read_bool(&mut self) -> Result<bool, GovernanceAdmissionError> {
        match self.read_exact(1)?[0] {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(GovernanceAdmissionError::CorruptDurableCheckpoint(format!(
                "invalid bool tag {other}"
            ))),
        }
    }

    pub(super) fn read_u32(&mut self) -> Result<u32, GovernanceAdmissionError> {
        let b = self.read_exact(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(super) fn read_u64(&mut self) -> Result<u64, GovernanceAdmissionError> {
        let b = self.read_exact(8)?;
        Ok(u64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    pub(super) fn read_str(&mut self) -> Result<String, GovernanceAdmissionError> {
        let len = self.read_u32()? as usize;
        if len > 65_536 {
            return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(format!(
                "excessive string length {len}"
            )));
        }
        let bytes = self.read_exact(len)?;
        std::str::from_utf8(bytes).map(str::to_owned).map_err(|e| {
            GovernanceAdmissionError::CorruptDurableCheckpoint(format!("invalid utf8: {e}"))
        })
    }

    pub(super) fn read_opt_str(&mut self) -> Result<Option<String>, GovernanceAdmissionError> {
        if self.read_bool()? {
            Ok(Some(self.read_str()?))
        } else {
            Ok(None)
        }
    }

    pub(super) fn read_str_vec(&mut self, max_items: usize) -> Result<Vec<String>, GovernanceAdmissionError> {
        let count = self.read_u32()? as usize;
        if count > max_items {
            return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(format!(
                "excessive vector count {count} > {max_items}"
            )));
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(self.read_str()?);
        }
        Ok(out)
    }
}

/// Constant-time 32-byte digest comparison avoiding short-circuit timing leaks (SM29).
pub(super) fn constant_time_eq_32(lhs: &[u8], rhs: &[u8; 32]) -> bool {
    if lhs.len() != 32 {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= std::hint::black_box(lhs[i] ^ rhs[i]);
    }
    std::hint::black_box(diff) == 0
}

/// Zero-dependency FIPS 180-4 SHA-256 exposed for sealing canonical durable governance artifacts
/// (`MGV1` admission checkpoints and `MGF1` runtime fact-graph checkpoints).
pub fn governance_sha256_bytes(input: &[u8]) -> [u8; 32] {
    sha256_bytes(input)
}

/// Zero-dependency FIPS 180-4 SHA-256 used to seal canonical `MGV1` durable checkpoints.
pub(super) fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(input.len() + 72);
    msg.extend_from_slice(input);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

