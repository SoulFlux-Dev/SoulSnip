//! Zero-dependency FIPS 180-4 SHA-256 file digests and fast in-memory pixel fingerprints.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use egui::ColorImage;

use crate::smart_png::{MAX_PNG_INPUT_BYTES, SmartPngError};

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H_INIT: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// Streaming FIPS 180-4 SHA-256 hasher.
#[derive(Clone, Debug)]
pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self { state: H_INIT, buf: [0u8; 64], buf_len: 0, total_len: 0 }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        let mut chunks = data.chunks_exact(64);
        for chunk in &mut chunks {
            let block: &[u8; 64] = chunk.try_into().unwrap();
            self.compress(block);
        }
        let rem = chunks.remainder();
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = [0u8; 32];
        for (i, &word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    pub fn finalize_hex(self) -> String {
        let bytes = self.finalize();
        let mut hex = String::with_capacity(64);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for b in bytes {
            hex.push(HEX[(b >> 4) as usize] as char);
            hex.push(HEX[(b & 0x0f) as usize] as char);
        }
        hex
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

/// Cryptographic digest and exact byte length of an on-disk workspace artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDigest {
    pub sha256: String,
    pub len: u64,
}

impl FileDigest {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        Self { sha256: hasher.finalize_hex(), len: bytes.len() as u64 }
    }

    pub fn from_path_optional(path: &Path) -> Result<Option<Self>, SmartPngError> {
        super::reject_redirect(path)?;
        match fs::metadata(path) {
            Ok(meta) if !meta.is_file() || meta.len() > MAX_PNG_INPUT_BYTES as u64 => {
                Err(super::error("Invalid or oversized review file"))
            }
            Ok(meta) => {
                let mut file = File::open(path).map_err(super::io)?;
                let mut hasher = Sha256::new();
                let mut buf = [0u8; 65_536];
                let mut total = 0u64;
                loop {
                    let read = file.read(&mut buf).map_err(super::io)?;
                    if read == 0 {
                        break;
                    }
                    total = total.saturating_add(read as u64);
                    if total > MAX_PNG_INPUT_BYTES as u64 {
                        return Err(super::error("Invalid or oversized review file"));
                    }
                    hasher.update(&buf[..read]);
                }
                let _ = meta;
                Ok(Some(Self { sha256: hasher.finalize_hex(), len: total }))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(super::io(e)),
        }
    }

    pub fn to_compact_string(&self) -> String {
        format!("{}:{}", self.sha256, self.len)
    }

    pub fn from_compact_str(s: &str) -> Result<Self, SmartPngError> {
        let Some((hex, len_str)) = s.split_once(':') else {
            return Err(super::error("Invalid file digest format"));
        };
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(super::error("Invalid SHA-256 digest hex"));
        }
        let len = len_str.parse::<u64>().map_err(|_| super::error("Invalid file digest length"))?;
        Ok(Self { sha256: hex.to_ascii_lowercase(), len })
    }
}

/// Fast non-cryptographic pixel fingerprint for zero-allocation raster change detection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelDigest {
    pub width: usize,
    pub height: usize,
    pub crc32: u32,
    pub fnv64: u64,
}

impl PixelDigest {
    pub fn from_color_image(image: &ColorImage) -> Self {
        const CHUNK_PIXELS: usize = 1024;
        let mut buf = [0u8; CHUNK_PIXELS * 4];
        let mut crc = crc32fast::Hasher::new();
        let mut fnv: u64 = 0xcbf29ce484222325;
        const FNV_PRIME: u64 = 0x100000001b3;

        for chunk in image.pixels.chunks(CHUNK_PIXELS) {
            let mut off = 0usize;
            for px in chunk {
                let rgba = px.to_srgba_unmultiplied();
                buf[off..off + 4].copy_from_slice(&rgba);
                off += 4;
                fnv ^= u32::from_le_bytes(rgba) as u64;
                fnv = fnv.wrapping_mul(FNV_PRIME);
            }
            crc.update(&buf[..off]);
        }

        Self {
            width: image.size[0],
            height: image.size[1],
            crc32: crc.finalize(),
            fnv64: fnv,
        }
    }

    pub fn to_compact_string(&self) -> String {
        format!("{}x{}:{:08x}:{:016x}", self.width, self.height, self.crc32, self.fnv64)
    }

    pub fn from_compact_str(s: &str) -> Result<Self, SmartPngError> {
        let mut parts = s.split(':');
        let Some(dims) = parts.next() else {
            return Err(super::error("Invalid pixel digest format"));
        };
        let Some(crc_hex) = parts.next() else {
            return Err(super::error("Invalid pixel digest format"));
        };
        let Some(fnv_hex) = parts.next() else {
            return Err(super::error("Invalid pixel digest format"));
        };
        if parts.next().is_some() {
            return Err(super::error("Invalid pixel digest format"));
        }
        let Some((w_str, h_str)) = dims.split_once('x') else {
            return Err(super::error("Invalid pixel digest dimensions"));
        };
        let width =
            w_str.parse::<usize>().map_err(|_| super::error("Invalid pixel digest width"))?;
        let height =
            h_str.parse::<usize>().map_err(|_| super::error("Invalid pixel digest height"))?;
        if crc_hex.len() != 8 || fnv_hex.len() != 16 {
            return Err(super::error("Invalid pixel digest checksum length"));
        }
        let crc32 =
            u32::from_str_radix(crc_hex, 16).map_err(|_| super::error("Invalid pixel digest crc"))?;
        let fnv64 =
            u64::from_str_radix(fnv_hex, 16).map_err(|_| super::error("Invalid pixel digest fnv"))?;
        Ok(Self { width, height, crc32, fnv64 })
    }
}
