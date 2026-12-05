// Gamepad Shell - QR code encoder
//
// Just enough of ISO/IEC 18004 to put a short URL on screen for a phone
// camera: byte mode, error correction level M, versions 1-10 (up to 213
// bytes). The phone setup page's URL is about 60 bytes, version 4 or 5.
// Written out here rather than vendored: no QR crate is in this
// project's offline vendor tree, and this is small and fully tested
// (the tests check it against known-good symbols and a real decoder in
// development).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

/// Per version (1-based index), level M: (ec codewords per block,
/// [(block count, data codewords per block); 2]).
const M_BLOCKS: [(usize, [(usize, usize); 2]); 10] = [
    (10, [(1, 16), (0, 0)]),
    (16, [(1, 28), (0, 0)]),
    (26, [(1, 44), (0, 0)]),
    (18, [(2, 32), (0, 0)]),
    (24, [(2, 43), (0, 0)]),
    (16, [(4, 27), (0, 0)]),
    (18, [(4, 31), (0, 0)]),
    (22, [(2, 38), (2, 39)]),
    (22, [(3, 36), (2, 37)]),
    (26, [(4, 43), (1, 44)]),
];

const ALIGNMENT: [&[usize]; 10] = [
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
];

/// Level M's two format bits.
const EC_LEVEL_M: u32 = 0b00;

/// A finished symbol: `size` x `size` modules, true = dark. No quiet
/// zone; leave four modules of light around it when drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrCode {
    pub size: usize,
    modules: Vec<bool>,
}

impl QrCode {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }
}

fn data_capacity(version: usize) -> usize {
    let (_, groups) = M_BLOCKS[version - 1];
    groups.iter().map(|(n, k)| n * k).sum()
}

/// Encodes `data` in the smallest version that fits, or `None` if it is
/// longer than version 10 holds.
pub fn encode(data: &[u8]) -> Option<QrCode> {
    let version = (1..=10).find(|&v| {
        let count_bits = if v < 10 { 8 } else { 16 };
        4 + count_bits + data.len() * 8 <= data_capacity(v) * 8
    })?;
    Some(encode_version(data, version, None))
}

fn encode_version(data: &[u8], version: usize, force_mask: Option<u8>) -> QrCode {
    let codewords = interleave(version, &data_codewords(data, version));
    let size = 17 + 4 * version;
    let mut base = Matrix::new(size);
    base.draw_function_patterns(version);
    base.draw_codewords(&codewords);
    let masks: Vec<u8> = match force_mask {
        Some(mask) => vec![mask],
        None => (0..8).collect(),
    };
    let mut best: Option<(u32, Matrix)> = None;
    for mask in masks {
        let mut m = base.clone();
        m.apply_mask(mask);
        m.draw_format(mask);
        let penalty = m.penalty();
        if best.as_ref().is_none_or(|(p, _)| penalty < *p) {
            best = Some((penalty, m));
        }
    }
    let (_, m) = best.expect("at least one mask");
    QrCode { size, modules: m.dark }
}

struct Bits(Vec<bool>);

impl Bits {
    fn push(&mut self, value: u32, count: usize) {
        for i in (0..count).rev() {
            self.0.push((value >> i) & 1 == 1);
        }
    }
}

fn data_codewords(data: &[u8], version: usize) -> Vec<u8> {
    let capacity = data_capacity(version);
    let mut bits = Bits(Vec::new());
    bits.push(0b0100, 4);
    bits.push(data.len() as u32, if version < 10 { 8 } else { 16 });
    for &byte in data {
        bits.push(byte as u32, 8);
    }
    let terminator = (capacity * 8 - bits.0.len()).min(4);
    bits.push(0, terminator);
    while bits.0.len() % 8 != 0 {
        bits.0.push(false);
    }
    let mut bytes: Vec<u8> = bits.0.chunks(8).map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8)).collect();
    for pad in [0xEC, 0x11].iter().cycle() {
        if bytes.len() >= capacity {
            break;
        }
        bytes.push(*pad);
    }
    bytes
}

// ------------------------------------------------- Reed-Solomon, GF(256)

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0u8;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        let carry = a & 0x80 != 0;
        a <<= 1;
        if carry {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    product
}

/// The generator polynomial's coefficients (leading 1 dropped).
fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![0u8; degree];
    poly[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            poly[j] = gf_mul(poly[j], root);
            if j + 1 < degree {
                poly[j] ^= poly[j + 1];
            }
        }
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], generator: &[u8]) -> Vec<u8> {
    let mut remainder = vec![0u8; generator.len()];
    for &byte in data {
        let factor = byte ^ remainder.remove(0);
        remainder.push(0);
        for (r, &g) in remainder.iter_mut().zip(generator) {
            *r ^= gf_mul(g, factor);
        }
    }
    remainder
}

fn interleave(version: usize, data: &[u8]) -> Vec<u8> {
    let (ec_len, groups) = M_BLOCKS[version - 1];
    let generator = rs_generator(ec_len);
    let mut blocks: Vec<(&[u8], Vec<u8>)> = Vec::new();
    let mut offset = 0;
    for (count, len) in groups {
        for _ in 0..count {
            let block = &data[offset..offset + len];
            offset += len;
            blocks.push((block, rs_remainder(block, &generator)));
        }
    }
    let longest = blocks.iter().map(|(d, _)| d.len()).max().unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..longest {
        for (d, _) in &blocks {
            if let Some(&byte) = d.get(i) {
                out.push(byte);
            }
        }
    }
    for i in 0..ec_len {
        for (_, ec) in &blocks {
            out.push(ec[i]);
        }
    }
    out
}

// --------------------------------------------------------------- matrix

#[derive(Clone)]
struct Matrix {
    size: usize,
    dark: Vec<bool>,
    /// Function patterns: neither data nor masked.
    reserved: Vec<bool>,
}

fn bch(value: u32, generator: u32, generator_degree: u32) -> u32 {
    let mut remainder = value << generator_degree;
    let top = 31 - generator.leading_zeros();
    while remainder != 0 && 31 - remainder.leading_zeros() >= top {
        remainder ^= generator << (31 - remainder.leading_zeros() - top);
    }
    (value << generator_degree) | remainder
}

impl Matrix {
    fn new(size: usize) -> Self {
        Self { size, dark: vec![false; size * size], reserved: vec![false; size * size] }
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        self.dark[y * self.size + x] = dark;
        self.reserved[y * self.size + x] = true;
    }

    fn finder(&mut self, cx: isize, cy: isize) {
        for dy in -4..=4isize {
            for dx in -4..=4isize {
                let (x, y) = (cx + dx, cy + dy);
                if x < 0 || y < 0 || x >= self.size as isize || y >= self.size as isize {
                    continue;
                }
                let ring = dx.abs().max(dy.abs());
                self.set(x as usize, y as usize, ring != 2 && ring != 4);
            }
        }
    }

    fn draw_function_patterns(&mut self, version: usize) {
        let s = self.size;
        for i in 0..s {
            self.set(6, i, i % 2 == 0);
            self.set(i, 6, i % 2 == 0);
        }
        self.finder(3, 3);
        self.finder(s as isize - 4, 3);
        self.finder(3, s as isize - 4);
        let positions = ALIGNMENT[version - 1];
        for &ay in positions {
            for &ax in positions {
                let on_finder = (ax == 6 && ay == 6) || (ax == 6 && ay == *positions.last().unwrap()) || (ay == 6 && ax == *positions.last().unwrap());
                if on_finder {
                    continue;
                }
                for dy in -2..=2isize {
                    for dx in -2..=2isize {
                        let ring = dx.abs().max(dy.abs());
                        self.set((ax as isize + dx) as usize, (ay as isize + dy) as usize, ring != 1);
                    }
                }
            }
        }
        // Reserve the format areas (written per mask) and the dark module.
        self.draw_format(0);
        if version >= 7 {
            let info = bch(version as u32, 0x1F25, 12);
            for i in 0..18 {
                let bit = (info >> i) & 1 == 1;
                let (a, b) = (s - 11 + i % 3, i / 3);
                self.set(a, b, bit);
                self.set(b, a, bit);
            }
        }
    }

    fn draw_format(&mut self, mask: u8) {
        let s = self.size;
        let bits = bch((EC_LEVEL_M << 3) | mask as u32, 0x537, 10) ^ 0x5412;
        let bit = |i: usize| (bits >> i) & 1 == 1;
        for i in 0..=5 {
            self.set(8, i, bit(i));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.set(s - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.set(8, s - 15 + i, bit(i));
        }
        self.set(8, s - 8, true);
    }

    fn draw_codewords(&mut self, codewords: &[u8]) {
        let s = self.size;
        let bits: Vec<bool> = codewords.iter().flat_map(|b| (0..8).rev().map(move |i| (b >> i) & 1 == 1)).collect();
        let mut index = 0;
        let mut right = s as isize - 1;
        while right >= 1 {
            if right == 6 {
                right = 5;
            }
            for vert in 0..s {
                for j in 0..2 {
                    let x = (right - j) as usize;
                    let upward = ((right + 1) & 2) == 0;
                    let y = if upward { s - 1 - vert } else { vert };
                    if !self.reserved[y * s + x] {
                        self.dark[y * s + x] = bits.get(index).copied().unwrap_or(false);
                        index += 1;
                    }
                }
            }
            right -= 2;
        }
    }

    fn apply_mask(&mut self, mask: u8) {
        let s = self.size;
        for y in 0..s {
            for x in 0..s {
                if self.reserved[y * s + x] {
                    continue;
                }
                let flip = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => (x * y) % 2 + (x * y) % 3 == 0,
                    6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
                    _ => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
                };
                if flip {
                    self.dark[y * s + x] ^= true;
                }
            }
        }
    }

    /// The standard's penalty score; the mask with the lowest wins.
    fn penalty(&self) -> u32 {
        let s = self.size;
        let at = |x: usize, y: usize| self.dark[y * s + x];
        let mut score = 0;
        // Runs of five or more, and finder-like patterns, in both directions.
        for transpose in [false, true] {
            for a in 0..s {
                let line: Vec<bool> = (0..s).map(|b| if transpose { at(a, b) } else { at(b, a) }).collect();
                let mut run = 1;
                for b in 1..=s {
                    if b < s && line[b] == line[b - 1] {
                        run += 1;
                    } else {
                        if run >= 5 {
                            score += 3 + (run - 5) as u32;
                        }
                        run = 1;
                    }
                }
                let pattern = [true, false, true, true, true, false, true];
                for b in 0..s.saturating_sub(6) {
                    if line[b..b + 7] == pattern {
                        let light = |from: isize, to: isize| (from..to).all(|i| i < 0 || i >= s as isize || !line[i as usize]);
                        if light(b as isize - 4, b as isize) || light(b as isize + 7, b as isize + 11) {
                            score += 40;
                        }
                    }
                }
            }
        }
        for y in 0..s - 1 {
            for x in 0..s - 1 {
                let c = at(x, y);
                if at(x + 1, y) == c && at(x, y + 1) == c && at(x + 1, y + 1) == c {
                    score += 3;
                }
            }
        }
        let dark = self.dark.iter().filter(|&&d| d).count();
        let percent = dark * 100 / (s * s);
        score += (percent.abs_diff(50) / 5) as u32 * 10;
        score
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(code: &QrCode) -> Vec<String> {
        (0..code.size).map(|y| (0..code.size).map(|x| if code.get(x, y) { '1' } else { '0' }).collect()).collect()
    }

    #[test]
    fn versions_by_length() {
        assert_eq!(encode(b"hello").unwrap().size, 21);
        let url = b"http://192.168.100.200:8137/#t=0123456789abcdef0123456789abcdef";
        assert_eq!(encode(url).unwrap().size, 17 + 4 * 5);
        assert_eq!(encode(&[b'a'; 213]).unwrap().size, 57);
        assert!(encode(&[b'a'; 214]).is_none());
    }

    #[test]
    fn reed_solomon_known_vector() {
        // ISO/IEC 18004 annex I's example: "01234567" at 1-M.
        let data = [0x10, 0x20, 0x0C, 0x56, 0x61, 0x80, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11];
        assert_eq!(rs_remainder(&data, &rs_generator(10)), vec![0xA5, 0x24, 0xD4, 0xC1, 0xED, 0x36, 0xC7, 0x87, 0x2C, 0x55]);
    }

    #[test]
    fn format_bits() {
        // Level M, mask 0 is 101010000010010 in the standard's table.
        assert_eq!(bch(0, 0x537, 10) ^ 0x5412, 0b101010000010010);
        // Version 7's version information block.
        assert_eq!(bch(7, 0x1F25, 12), 0b000111110010010100);
    }

    /// Byte-for-byte equal to the python `qrcode` package's output for
    /// the same text, version, level and mask (generated with
    /// qrcode.QRCode(version=1, error_correction=M, mask_pattern=2)).
    #[test]
    fn matches_reference_symbol() {
        let code = encode_version(b"hello", 1, Some(2));
        let expected = [
            "111111100000001111111",
            "100000100101101000001",
            "101110101011101011101",
            "101110101010101011101",
            "101110101010101011101",
            "100000101001001000001",
            "111111101010101111111",
            "000000001010000000000",
            "101111100011001111100",
            "111010010011111001101",
            "011010100000101101110",
            "000011010001111001100",
            "010100111100100100001",
            "000000001110100101001",
            "111111100101010010110",
            "100000101010000111110",
            "101110101101010010010",
            "101110101101111101000",
            "101110101000101100100",
            "100000100101111011100",
            "111111101000100010010",
        ];
        assert_eq!(rows(&code), expected);
    }

    /// Writes symbols for every version and mask to $QR_DUMP, for
    /// comparing with another encoder and a decoder in development.
    #[test]
    #[ignore]
    fn dump_for_cross_check() {
        let dir = std::path::PathBuf::from(std::env::var("QR_DUMP").expect("QR_DUMP"));
        for version in 1..=10usize {
            let len = data_capacity(version) - if version < 10 { 2 } else { 3 };
            let text: Vec<u8> = (0..len).map(|i| b"http://192.168.1.2:8137/#t=abcdef0123456789"[i % 43]).collect();
            for mask in 0..8u8 {
                let code = encode_version(&text, version, Some(mask));
                std::fs::write(dir.join(format!("v{version}m{mask}.txt")), rows(&code).join("\n")).unwrap();
            }
            std::fs::write(dir.join(format!("v{version}.data")), &text).unwrap();
            let auto = encode(&text).unwrap();
            std::fs::write(dir.join(format!("v{version}auto.txt")), rows(&auto).join("\n")).unwrap();
        }
    }
}
