//! Pure-Rust zero-dependency ISO/IEC 18004 QR Code encoder and SVG generator.
//!
//! Supports Byte-mode UTF-8 payloads across QR Versions 1..=10 (up to 213 bytes at Error
//! Correction Level M, automatically stepping to Level L up to 271 bytes for long URLs), with
//! full GF(256) Reed-Solomon error correction, 8-mask ISO penalty evaluation, and compact
//! horizontal-run-merged SVG `<path>` output suitable for direct NSH display.

use base64::{Engine as _, engine::general_purpose::STANDARD};

use crate::PlatformError;

/// Default quiet zone border in QR modules (ISO/IEC 18004 recommends 4 modules).
const QUIET_ZONE_MODULES: usize = 4;

/// Error correction level used when encoding a QR symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QrEccLevel {
    /// ~7% recovery capacity (up to 271 UTF-8 bytes in Version 10).
    Low,
    /// ~15% recovery capacity (default; up to 213 UTF-8 bytes in Version 10).
    Medium,
}

impl QrEccLevel {
    const fn format_bits(self) -> u16 {
        match self {
            Self::Low => 0b01,
            Self::Medium => 0b00,
        }
    }
}

/// Decoded/generated square QR module matrix (`size x size` booleans where `true` = dark module).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    version: u8,
    ecc: QrEccLevel,
    size: usize,
    modules: Vec<bool>,
}

impl QrMatrix {
    /// Returns the QR version (`1..=10`).
    #[must_use]
    pub const fn version(&self) -> u8 {
        self.version
    }

    /// Returns the selected error correction level.
    #[must_use]
    pub const fn ecc_level(&self) -> QrEccLevel {
        self.ecc
    }

    /// Returns the matrix edge length in modules (`4 * version + 17`).
    #[must_use]
    pub const fn size(&self) -> usize {
        self.size
    }

    /// Returns `true` when the module at `(row, col)` is dark (`false` if out of bounds).
    #[must_use]
    pub fn is_dark(&self, row: usize, col: usize) -> bool {
        if row >= self.size || col >= self.size {
            return false;
        }
        self.modules[row * self.size + col]
    }

    /// Renders this QR matrix as a crisp standalone SVG document with a 4-module white quiet zone.
    #[must_use]
    pub fn to_svg(&self) -> String {
        let total = self.size + QUIET_ZONE_MODULES * 2;
        let mut path = String::with_capacity(self.size * self.size * 2);

        for r in 0..self.size {
            let y = r + QUIET_ZONE_MODULES;
            let mut c = 0;
            while c < self.size {
                if !self.is_dark(r, c) {
                    c += 1;
                    continue;
                }
                let start = c;
                while c < self.size && self.is_dark(r, c) {
                    c += 1;
                }
                let run = c - start;
                let x = start + QUIET_ZONE_MODULES;
                path.push_str(&format!("M{x} {y}h{run}v1h-{run}z"));
            }
        }

        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" shape-rendering=\"crispEdges\"><rect width=\"{total}\" height=\"{total}\" fill=\"#FFFFFF\"/><path d=\"{path}\" fill=\"#111111\"/></svg>"
        )
    }
}

#[derive(Clone, Copy)]
struct VersionSpec {
    version: u8,
    ecc: QrEccLevel,
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
}

impl VersionSpec {
    const fn total_data_codewords(self) -> usize {
        self.g1_blocks * self.g1_data + self.g2_blocks * self.g2_data
    }

    const fn byte_capacity(self) -> usize {
        let header_bits = if self.version <= 9 { 4 + 8 } else { 4 + 16 };
        let avail_bits = self.total_data_codewords() * 8;
        avail_bits.saturating_sub(header_bits) / 8
    }
}

/// ISO/IEC 18004 Table 9 specs for Versions 1..=10 at ECC Level M.
const VERSION_SPECS_M: [VersionSpec; 10] = [
    VersionSpec {
        version: 1,
        ecc: QrEccLevel::Medium,
        ec_per_block: 10,
        g1_blocks: 1,
        g1_data: 16,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 2,
        ecc: QrEccLevel::Medium,
        ec_per_block: 16,
        g1_blocks: 1,
        g1_data: 28,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 3,
        ecc: QrEccLevel::Medium,
        ec_per_block: 26,
        g1_blocks: 1,
        g1_data: 44,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 4,
        ecc: QrEccLevel::Medium,
        ec_per_block: 18,
        g1_blocks: 2,
        g1_data: 32,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 5,
        ecc: QrEccLevel::Medium,
        ec_per_block: 24,
        g1_blocks: 2,
        g1_data: 43,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 6,
        ecc: QrEccLevel::Medium,
        ec_per_block: 16,
        g1_blocks: 4,
        g1_data: 27,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 7,
        ecc: QrEccLevel::Medium,
        ec_per_block: 18,
        g1_blocks: 4,
        g1_data: 31,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 8,
        ecc: QrEccLevel::Medium,
        ec_per_block: 22,
        g1_blocks: 2,
        g1_data: 38,
        g2_blocks: 2,
        g2_data: 39,
    },
    VersionSpec {
        version: 9,
        ecc: QrEccLevel::Medium,
        ec_per_block: 22,
        g1_blocks: 3,
        g1_data: 36,
        g2_blocks: 2,
        g2_data: 37,
    },
    VersionSpec {
        version: 10,
        ecc: QrEccLevel::Medium,
        ec_per_block: 26,
        g1_blocks: 4,
        g1_data: 43,
        g2_blocks: 1,
        g2_data: 44,
    },
];

/// ISO/IEC 18004 Table 9 specs for Versions 1..=10 at ECC Level L (fallback for >213-byte URLs).
const VERSION_SPECS_L: [VersionSpec; 10] = [
    VersionSpec {
        version: 1,
        ecc: QrEccLevel::Low,
        ec_per_block: 7,
        g1_blocks: 1,
        g1_data: 19,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 2,
        ecc: QrEccLevel::Low,
        ec_per_block: 10,
        g1_blocks: 1,
        g1_data: 34,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 3,
        ecc: QrEccLevel::Low,
        ec_per_block: 15,
        g1_blocks: 1,
        g1_data: 55,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 4,
        ecc: QrEccLevel::Low,
        ec_per_block: 20,
        g1_blocks: 1,
        g1_data: 80,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 5,
        ecc: QrEccLevel::Low,
        ec_per_block: 26,
        g1_blocks: 1,
        g1_data: 108,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 6,
        ecc: QrEccLevel::Low,
        ec_per_block: 18,
        g1_blocks: 2,
        g1_data: 68,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 7,
        ecc: QrEccLevel::Low,
        ec_per_block: 20,
        g1_blocks: 2,
        g1_data: 78,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 8,
        ecc: QrEccLevel::Low,
        ec_per_block: 24,
        g1_blocks: 2,
        g1_data: 97,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 9,
        ecc: QrEccLevel::Low,
        ec_per_block: 30,
        g1_blocks: 2,
        g1_data: 116,
        g2_blocks: 0,
        g2_data: 0,
    },
    VersionSpec {
        version: 10,
        ecc: QrEccLevel::Low,
        ec_per_block: 18,
        g1_blocks: 2,
        g1_data: 68,
        g2_blocks: 2,
        g2_data: 69,
    },
];

fn alignment_centers(version: u8) -> &'static [usize] {
    match version {
        2 => &[6, 18],
        3 => &[6, 22],
        4 => &[6, 26],
        5 => &[6, 30],
        6 => &[6, 34],
        7 => &[6, 22, 38],
        8 => &[6, 24, 42],
        9 => &[6, 26, 46],
        10 => &[6, 28, 50],
        _ => &[],
    }
}

/// Encodes `data` into a scannable ISO/IEC 18004 QR Code [`QrMatrix`].
///
/// # Errors
/// Returns [`PlatformError::QrEncode`] if `data` is empty or exceeds the 271-byte Version 10 limit.
pub fn encode_qr_matrix(data: &str) -> Result<QrMatrix, PlatformError> {
    let bytes = data.as_bytes();
    if bytes.is_empty() {
        return Err(PlatformError::QrEncode(
            "QR payload must not be empty".to_owned(),
        ));
    }

    let spec = VERSION_SPECS_M
        .iter()
        .find(|s| bytes.len() <= s.byte_capacity())
        .or_else(|| {
            VERSION_SPECS_L
                .iter()
                .find(|s| bytes.len() <= s.byte_capacity())
        })
        .copied()
        .ok_or_else(|| {
            PlatformError::QrEncode(format!(
                "QR payload length ({} bytes) exceeds 271-byte maximum",
                bytes.len()
            ))
        })?;

    let data_codewords = build_byte_mode_codewords(bytes, spec);
    let interleaved = interleave_with_ecc(&data_codewords, spec);

    let size = usize::from(spec.version) * 4 + 17;
    let mut base_modules = vec![false; size * size];
    let mut is_function = vec![false; size * size];

    place_function_patterns(size, spec.version, &mut base_modules, &mut is_function);
    place_data_bits(size, &interleaved, &mut base_modules, &is_function);

    let mut best_modules = Vec::new();
    let mut best_penalty = u32::MAX;

    for mask in 0_u8..8 {
        let mut candidate = base_modules.clone();
        apply_mask(size, mask, &mut candidate, &is_function);
        write_format_bits(size, spec.ecc, mask, &mut candidate);
        if spec.version >= 7 {
            write_version_bits(size, spec.version, &mut candidate);
        }
        let penalty = evaluate_penalty(size, &candidate);
        if penalty < best_penalty {
            best_penalty = penalty;
            best_modules = candidate;
        }
    }

    Ok(QrMatrix {
        version: spec.version,
        ecc: spec.ecc,
        size,
        modules: best_modules,
    })
}

/// Encodes `data` as a crisp standalone SVG QR Code document.
///
/// # Errors
/// Returns [`PlatformError::QrEncode`] if `data` is empty or exceeds the 271-byte maximum.
pub fn encode_qr_svg(data: &str) -> Result<String, PlatformError> {
    Ok(encode_qr_matrix(data)?.to_svg())
}

/// Encodes `data` as a `data:image/svg+xml;base64,...` URI ready for NSH `ImageSrc::Uri`.
///
/// # Errors
/// Returns [`PlatformError::QrEncode`] if `data` is empty or exceeds the 271-byte maximum.
pub fn encode_qr_svg_data_uri(data: &str) -> Result<String, PlatformError> {
    let svg = encode_qr_svg(data)?;
    let encoded = STANDARD.encode(svg.as_bytes());
    Ok(format!("data:image/svg+xml;base64,{encoded}"))
}

fn push_bits(bits: &mut Vec<bool>, value: u32, width: usize) {
    for shift in (0..width).rev() {
        bits.push(((value >> shift) & 1) != 0);
    }
}

fn build_byte_mode_codewords(payload: &[u8], spec: VersionSpec) -> Vec<u8> {
    let total_cw = spec.total_data_codewords();
    let total_bits = total_cw * 8;
    let mut bits = Vec::with_capacity(total_bits);

    // Byte mode indicator (`0100`).
    push_bits(&mut bits, 0b0100, 4);
    let count_bits = if spec.version <= 9 { 8 } else { 16 };
    push_bits(&mut bits, payload.len() as u32, count_bits);
    for &b in payload {
        push_bits(&mut bits, u32::from(b), 8);
    }

    // Terminator (up to 4 zero bits) and pad to byte boundary.
    let terminator_len = total_bits.saturating_sub(bits.len()).min(4);
    push_bits(&mut bits, 0, terminator_len);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }

    let mut codewords = Vec::with_capacity(total_cw);
    let (chunks, _) = bits.as_chunks::<8>();
    for chunk in chunks {
        let mut byte = 0_u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        codewords.push(byte);
    }

    let pad_bytes = [0xEC_u8, 0x11_u8];
    let mut pad_idx = 0;
    while codewords.len() < total_cw {
        codewords.push(pad_bytes[pad_idx & 1]);
        pad_idx += 1;
    }
    codewords
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0_u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            product ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    product
}

fn rs_generator_poly(degree: usize) -> Vec<u8> {
    let mut poly = vec![1_u8];
    let mut root = 1_u8;
    for _ in 0..degree {
        let mut next = vec![0_u8; poly.len() + 1];
        for (idx, &coeff) in poly.iter().enumerate() {
            next[idx] ^= coeff;
            next[idx + 1] ^= gf_mul(coeff, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_compute_ecc(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gen_poly = rs_generator_poly(ec_len);
    let mut rem = vec![0_u8; ec_len];
    for &byte in data {
        let factor = byte ^ rem[0];
        rem.rotate_left(1);
        rem[ec_len - 1] = 0;
        for (r, &g) in rem.iter_mut().zip(gen_poly.iter().skip(1)) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

fn interleave_with_ecc(data_cw: &[u8], spec: VersionSpec) -> Vec<u8> {
    let mut data_blocks: Vec<&[u8]> = Vec::with_capacity(spec.g1_blocks + spec.g2_blocks);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(spec.g1_blocks + spec.g2_blocks);

    let mut offset = 0;
    for _ in 0..spec.g1_blocks {
        let block = &data_cw[offset..offset + spec.g1_data];
        offset += spec.g1_data;
        ec_blocks.push(rs_compute_ecc(block, spec.ec_per_block));
        data_blocks.push(block);
    }
    for _ in 0..spec.g2_blocks {
        let block = &data_cw[offset..offset + spec.g2_data];
        offset += spec.g2_data;
        ec_blocks.push(rs_compute_ecc(block, spec.ec_per_block));
        data_blocks.push(block);
    }

    let max_data_len = spec.g1_data.max(spec.g2_data);
    let mut out = Vec::with_capacity(data_cw.len() + ec_blocks.len() * spec.ec_per_block);

    for col in 0..max_data_len {
        for block in &data_blocks {
            if let Some(&b) = block.get(col) {
                out.push(b);
            }
        }
    }
    for col in 0..spec.ec_per_block {
        for ec in &ec_blocks {
            if let Some(&b) = ec.get(col) {
                out.push(b);
            }
        }
    }
    out
}

fn set_fn_module(
    size: usize,
    row: usize,
    col: usize,
    dark: bool,
    modules: &mut [bool],
    is_function: &mut [bool],
) {
    let idx = row * size + col;
    modules[idx] = dark;
    is_function[idx] = true;
}

fn place_finder(
    size: usize,
    top: usize,
    left: usize,
    modules: &mut [bool],
    is_function: &mut [bool],
) {
    for dr in -1_isize..=7 {
        for dc in -1_isize..=7 {
            let r = top as isize + dr;
            let c = left as isize + dc;
            if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                continue;
            }
            let in_box = (0..=6).contains(&dr) && (0..=6).contains(&dc);
            let dark = in_box
                && (dr == 0
                    || dr == 6
                    || dc == 0
                    || dc == 6
                    || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
            set_fn_module(size, r as usize, c as usize, dark, modules, is_function);
        }
    }
}

fn place_alignment(
    size: usize,
    center_r: usize,
    center_c: usize,
    modules: &mut [bool],
    is_function: &mut [bool],
) {
    for dr in -2_isize..=2 {
        for dc in -2_isize..=2 {
            let r = (center_r as isize + dr) as usize;
            let c = (center_c as isize + dc) as usize;
            let dist = dr.abs().max(dc.abs());
            let dark = dist != 1;
            set_fn_module(size, r, c, dark, modules, is_function);
        }
    }
}

fn place_function_patterns(
    size: usize,
    version: u8,
    modules: &mut [bool],
    is_function: &mut [bool],
) {
    // Timing patterns first (finders and alignment patterns overlay them cleanly).
    for i in 0..size {
        let dark = i.is_multiple_of(2);
        set_fn_module(size, 6, i, dark, modules, is_function);
        set_fn_module(size, i, 6, dark, modules, is_function);
    }

    // Three 7x7 finder patterns + 1-module white separators.
    place_finder(size, 0, 0, modules, is_function);
    place_finder(size, 0, size - 7, modules, is_function);
    place_finder(size, size - 7, 0, modules, is_function);

    // Alignment patterns for Versions 2..=10.
    let centers = alignment_centers(version);
    if let Some(&last) = centers.last() {
        for &r in centers {
            for &c in centers {
                let overlaps_finder =
                    (r == 6 && c == 6) || (r == 6 && c == last) || (r == last && c == 6);
                if !overlaps_finder {
                    place_alignment(size, r, c, modules, is_function);
                }
            }
        }
    }

    // Reserve format information strips around finders.
    for i in 0..=8 {
        if i != 6 {
            set_fn_module(size, 8, i, false, modules, is_function);
            set_fn_module(size, i, 8, false, modules, is_function);
        }
    }
    for i in 0..8 {
        set_fn_module(size, 8, size - 1 - i, false, modules, is_function);
        set_fn_module(size, size - 1 - i, 8, false, modules, is_function);
    }
    // Fixed dark module at (4 * version + 9, 8).
    set_fn_module(
        size,
        usize::from(version) * 4 + 9,
        8,
        true,
        modules,
        is_function,
    );

    // Reserve version information blocks for Versions 7..=10.
    if version >= 7 {
        for r in 0..6 {
            for c in (size - 11)..(size - 8) {
                set_fn_module(size, r, c, false, modules, is_function);
                set_fn_module(size, c, r, false, modules, is_function);
            }
        }
    }
}

fn place_data_bits(size: usize, codewords: &[u8], modules: &mut [bool], is_function: &[bool]) {
    let total_bits = codewords.len() * 8;
    let mut bit_idx = 0_usize;
    let mut upward = true;
    let mut col = size as isize - 1;

    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let row = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let c = (col - dx) as usize;
                let idx = row * size + c;
                if is_function[idx] {
                    continue;
                }
                let dark = if bit_idx < total_bits {
                    ((codewords[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0
                } else {
                    false
                };
                modules[idx] = dark;
                bit_idx += 1;
            }
        }
        upward = !upward;
        col -= 2;
    }
}

fn apply_mask(size: usize, mask: u8, modules: &mut [bool], is_function: &[bool]) {
    for r in 0..size {
        for c in 0..size {
            let idx = r * size + c;
            if is_function[idx] {
                continue;
            }
            let invert = match mask {
                0 => (r + c).is_multiple_of(2),
                1 => r.is_multiple_of(2),
                2 => c.is_multiple_of(3),
                3 => (r + c).is_multiple_of(3),
                4 => ((r / 2) + (c / 3)).is_multiple_of(2),
                5 => (r * c).is_multiple_of(2) && (r * c).is_multiple_of(3),
                6 => (((r * c) % 2) + ((r * c) % 3)).is_multiple_of(2),
                7 => (((r + c) % 2) + ((r * c) % 3)).is_multiple_of(2),
                _ => false,
            };
            if invert {
                modules[idx] = !modules[idx];
            }
        }
    }
}

fn compute_format_bits(ecc: QrEccLevel, mask: u8) -> u16 {
    let data = (ecc.format_bits() << 3) | u16::from(mask & 0x7);
    let mut rem = data << 10;
    for shift in (0..5).rev() {
        if ((rem >> (shift + 10)) & 1) != 0 {
            rem ^= 0x537 << shift;
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

fn write_format_bits(size: usize, ecc: QrEccLevel, mask: u8, modules: &mut [bool]) {
    let bits = compute_format_bits(ecc, mask);

    // First copy around top-left finder (bits 14..0).
    let coords_a: [(usize, usize); 15] = [
        (8, 0),
        (8, 1),
        (8, 2),
        (8, 3),
        (8, 4),
        (8, 5),
        (8, 7),
        (8, 8),
        (7, 8),
        (5, 8),
        (4, 8),
        (3, 8),
        (2, 8),
        (1, 8),
        (0, 8),
    ];
    for (i, &(r, c)) in coords_a.iter().enumerate() {
        modules[r * size + c] = ((bits >> (14 - i)) & 1) != 0;
    }

    // Second copy split across bottom-left (bits 14..8) and top-right (bits 7..0).
    for i in 0..7 {
        let dark = ((bits >> (14 - i)) & 1) != 0;
        modules[(size - 1 - i) * size + 8] = dark;
    }
    for i in 0..8 {
        let dark = ((bits >> (7 - i)) & 1) != 0;
        modules[8 * size + (size - 8 + i)] = dark;
    }
}

fn compute_version_bits(version: u8) -> u32 {
    let data = u32::from(version);
    let mut rem = data << 12;
    for shift in (0..6).rev() {
        if ((rem >> (shift + 12)) & 1) != 0 {
            rem ^= 0x1F25 << shift;
        }
    }
    (data << 12) | rem
}

fn write_version_bits(size: usize, version: u8, modules: &mut [bool]) {
    let bits = compute_version_bits(version);
    for i in 0..18 {
        let dark = ((bits >> i) & 1) != 0;
        let a = size - 11 + (i % 3);
        let b = i / 3;
        modules[b * size + a] = dark;
        modules[a * size + b] = dark;
    }
}

fn evaluate_penalty(size: usize, modules: &[bool]) -> u32 {
    let mut penalty = 0_u32;

    // Rule 1: runs of >= 5 identical modules in rows and columns.
    for r in 0..size {
        let mut run_color = modules[r * size];
        let mut run_len = 1_u32;
        for c in 1..size {
            let color = modules[r * size + c];
            if color == run_color {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    penalty += 3 + (run_len - 5);
                }
                run_color = color;
                run_len = 1;
            }
        }
        if run_len >= 5 {
            penalty += 3 + (run_len - 5);
        }
    }
    for c in 0..size {
        let mut run_color = modules[c];
        let mut run_len = 1_u32;
        for r in 1..size {
            let color = modules[r * size + c];
            if color == run_color {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    penalty += 3 + (run_len - 5);
                }
                run_color = color;
                run_len = 1;
            }
        }
        if run_len >= 5 {
            penalty += 3 + (run_len - 5);
        }
    }

    // Rule 2: 2x2 uniform blocks.
    for r in 0..(size - 1) {
        for c in 0..(size - 1) {
            let color = modules[r * size + c];
            if modules[r * size + c + 1] == color
                && modules[(r + 1) * size + c] == color
                && modules[(r + 1) * size + c + 1] == color
            {
                penalty += 3;
            }
        }
    }

    // Rule 3: finder-like 1:1:3:1:1 patterns preceded/followed by 4 light modules.
    let pat_a = [
        true, false, true, true, true, false, true, false, false, false, false,
    ];
    let pat_b = [
        false, false, false, false, true, false, true, true, true, false, true,
    ];
    for r in 0..size {
        for c in 0..=size.saturating_sub(11) {
            let slice = &modules[r * size + c..r * size + c + 11];
            if slice == pat_a || slice == pat_b {
                penalty += 40;
            }
        }
    }
    for c in 0..size {
        for r in 0..=size.saturating_sub(11) {
            let mut match_a = true;
            let mut match_b = true;
            for k in 0..11 {
                let m = modules[(r + k) * size + c];
                if m != pat_a[k] {
                    match_a = false;
                }
                if m != pat_b[k] {
                    match_b = false;
                }
            }
            if match_a || match_b {
                penalty += 40;
            }
        }
    }

    // Rule 4: deviation of dark module ratio from 50%.
    let dark_count = modules.iter().filter(|&&m| m).count();
    let total = modules.len();
    let pct = (dark_count * 100) / total;
    let diff = pct.abs_diff(50) / 5;
    penalty += (diff as u32) * 10;

    penalty
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_qr_matrix_and_svg_for_share_urls() {
        let matrix =
            encode_qr_matrix("https://youtu.be/4X7DhyFcCEM?t=95").expect("encode short url");
        assert!(matrix.version() >= 2);
        assert_eq!(matrix.size(), usize::from(matrix.version()) * 4 + 17);
        assert_eq!(matrix.ecc_level(), QrEccLevel::Medium);

        // Top-left 7x7 finder corners and 3x3 center must be dark; white separator must be light.
        assert!(matrix.is_dark(0, 0));
        assert!(matrix.is_dark(3, 3));
        assert!(matrix.is_dark(6, 6));
        assert!(!matrix.is_dark(1, 1));
        assert!(!matrix.is_dark(7, 7));

        // Fixed dark module at (4 * version + 9, 8).
        assert!(matrix.is_dark(usize::from(matrix.version()) * 4 + 9, 8));

        let svg = encode_qr_svg("https://youtu.be/4X7DhyFcCEM?t=95").expect("encode svg");
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.contains("fill=\"#111111\""));

        let uri =
            encode_qr_svg_data_uri("https://youtu.be/4X7DhyFcCEM?t=95").expect("encode data uri");
        assert!(uri.starts_with("data:image/svg+xml;base64,"));
    }

    #[test]
    fn supports_long_urls_up_to_version_10_and_rejects_empty_or_oversized() {
        assert!(encode_qr_svg("").is_err());

        let long_url = format!(
            "https://www.youtube.com/watch?v=4X7DhyFcCEM&list={}",
            "a".repeat(180)
        );
        let matrix = encode_qr_matrix(&long_url).expect("encode long url");
        assert!(matrix.version() >= 7);

        let too_long = "x".repeat(300);
        assert!(encode_qr_svg(&too_long).is_err());
    }

    #[test]
    fn bch_format_and_version_codewords_match_iso_18004_reference_vectors() {
        // ISO/IEC 18004 Annex C: ECC M (00), Mask 0 (000) -> 0x5412.
        assert_eq!(compute_format_bits(QrEccLevel::Medium, 0), 0x5412);
        // ISO/IEC 18004 Annex C: ECC L (01), Mask 0 (000) -> 0x77C4.
        assert_eq!(compute_format_bits(QrEccLevel::Low, 0), 0x77C4);
        // ISO/IEC 18004 Annex D: Version 7 -> 0x07C94.
        assert_eq!(compute_version_bits(7), 0x07C94);
    }
}
