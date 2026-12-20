//! ISO/IEC 18004 QR Code Model 2 (Byte mode, ECC Level L, Versions 1..=25), quad renderer, and
//! base64url helpers for invitation codes.

use super::*;

const QUIET: usize = 2;

type Spec = (usize, usize, usize, usize);

// (ec_per_block, g1_blocks, g1_data_cw, g2_blocks); g2_data_cw = g1_data_cw + 1.
pub(super) const SPECS: [Spec; 25] = [
    (7, 1, 19, 0),
    (10, 1, 34, 0),
    (15, 1, 55, 0),
    (20, 1, 80, 0),
    (26, 1, 108, 0),
    (18, 2, 68, 0),
    (20, 2, 78, 0),
    (24, 2, 97, 0),
    (30, 2, 116, 0),
    (18, 2, 68, 2),
    (20, 4, 81, 0),
    (24, 2, 92, 2),
    (26, 4, 107, 0),
    (30, 3, 115, 1),
    (22, 5, 87, 1),
    (24, 5, 98, 1),
    (28, 1, 107, 5),
    (30, 5, 120, 1),
    (28, 3, 113, 4),
    (28, 3, 107, 5),
    (28, 4, 116, 4),
    (28, 2, 111, 7),
    (30, 4, 121, 5),
    (30, 6, 117, 4),
    (26, 8, 106, 4),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, row: usize, col: usize) -> bool {
        self.modules[row * self.size + col]
    }
}

pub fn render(
    id: &'static str,
    matrix: QrMatrix,
    px_size: gpui_kit::Pixels,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let desc = format!("{}x{}", matrix.size, matrix.size);
    div()
        .id(id)
        .test_support()
        .aria_label("Invitation QR code")
        .aria_description(desc)
        .size(px_size)
        .rounded(radius::ITEM)
        .bg(t.card_inset)
        .overflow_hidden()
        .child(
            canvas(
                |_, _, _| {},
                move |b, _, window, cx| {
                    let fg = theme(cx).fg;
                    let total = (matrix.size + QUIET * 2) as f32;
                    let side = b.size.width.min(b.size.height);
                    let cell = side / total;
                    let ox = b.origin.x + (b.size.width - side) / 2.;
                    let oy = b.origin.y + (b.size.height - side) / 2.;
                    for r in 0..matrix.size {
                        let mut c = 0;
                        while c < matrix.size {
                            if !matrix.get(r, c) {
                                c += 1;
                                continue;
                            }
                            let start = c;
                            while c < matrix.size && matrix.get(r, c) {
                                c += 1;
                            }
                            let x = ox + cell * (start + QUIET) as f32;
                            let y = oy + cell * (r + QUIET) as f32;
                            let w = cell * (c - start) as f32;
                            window.paint_quad(fill(Bounds::new(point(x, y), size(w, cell)), fg));
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

pub fn encode(data: &[u8]) -> Result<QrMatrix> {
    let (version, spec) = pick_version(data.len())
        .ok_or_else(|| Error::Other("Invitation payload is too large for a QR code.".into()))?;
    let (ec_len, g1_blocks, g1_data, g2_blocks) = spec;
    let total_data = g1_blocks * g1_data + g2_blocks * (g1_data + 1);
    let codewords = encode_bytes(data, version, total_data);
    let stream = interleave(&codewords, ec_len, g1_blocks, g1_data, g2_blocks);

    let dim = version * 4 + 17;
    let mut base = vec![false; dim * dim];
    let mut func = vec![false; dim * dim];
    draw_function_patterns(version, dim, &mut base, &mut func);
    place_bits(&stream, dim, &mut base, &func);

    let mut best_modules = base.clone();
    let mut best_penalty = usize::MAX;
    for mask in 0..8u8 {
        let mut candidate = base.clone();
        apply_mask(mask, dim, &mut candidate, &func);
        draw_format(mask, dim, &mut candidate, &mut func);
        let score = penalty(dim, &candidate);
        if score < best_penalty {
            best_penalty = score;
            best_modules = candidate;
        }
    }
    Ok(QrMatrix {
        size: dim,
        modules: best_modules,
    })
}

fn pick_version(len: usize) -> Option<(usize, Spec)> {
    SPECS.iter().enumerate().find_map(|(i, &spec)| {
        let version = i + 1;
        let total_data = spec.1 * spec.2 + spec.3 * (spec.2 + 1);
        let count_bits = if version <= 9 { 8 } else { 16 };
        (4 + count_bits + len * 8 <= total_data * 8).then_some((version, spec))
    })
}

fn encode_bytes(data: &[u8], version: usize, total_data: usize) -> Vec<u8> {
    let count_bits = if version <= 9 { 8 } else { 16 };
    let cap = total_data * 8;
    let mut bits = Vec::with_capacity(cap);
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, data.len(), count_bits);
    for &b in data {
        push_bits(&mut bits, b as usize, 8);
    }
    bits.resize((bits.len() + 4).min(cap).next_multiple_of(8), false);
    let mut out = Vec::with_capacity(total_data);
    for chunk in bits.as_chunks::<8>().0 {
        out.push(
            chunk
                .iter()
                .fold(0u8, |acc, &bit| (acc << 1) | u8::from(bit)),
        );
    }
    let mut pad = 0usize;
    while out.len() < total_data {
        out.push(if pad.is_multiple_of(2) { 0xec } else { 0x11 });
        pad += 1;
    }
    out
}

fn push_bits(bits: &mut Vec<bool>, val: usize, len: usize) {
    for i in (0..len).rev() {
        bits.push(((val >> i) & 1) != 0);
    }
}

fn interleave(
    codewords: &[u8],
    ec_len: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
) -> Vec<u8> {
    let mut blocks = Vec::with_capacity(g1_blocks + g2_blocks);
    let mut at = 0;
    for _ in 0..g1_blocks {
        blocks.push(&codewords[at..at + g1_data]);
        at += g1_data;
    }
    for _ in 0..g2_blocks {
        blocks.push(&codewords[at..at + g1_data + 1]);
        at += g1_data + 1;
    }
    let poly = rs_generator(ec_len);
    let ecs: Vec<Vec<u8>> = blocks.iter().map(|b| rs_remainder(b, &poly)).collect();
    let mut stream = Vec::with_capacity(codewords.len() + blocks.len() * ec_len);
    for i in 0..=g1_data {
        for block in &blocks {
            if let Some(&b) = block.get(i) {
                stream.push(b);
            }
        }
    }
    for i in 0..ec_len {
        for ec in &ecs {
            stream.push(ec[i]);
        }
    }
    stream
}

pub(super) fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut out = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            out ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1d;
        }
        b >>= 1;
    }
    out
}

pub(super) fn rs_generator(degree: usize) -> Vec<u8> {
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

pub(super) fn rs_remainder(data: &[u8], poly: &[u8]) -> Vec<u8> {
    let mut rem = vec![0u8; poly.len()];
    for &byte in data {
        let factor = byte ^ rem[0];
        rem.rotate_left(1);
        rem[poly.len() - 1] = 0;
        for (r, &g) in rem.iter_mut().zip(poly) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

pub(super) fn alignment_centers(version: usize) -> Vec<usize> {
    if version == 1 {
        return Vec::new();
    }
    let n = version / 7 + 2;
    let last = version * 4 + 10;
    let step = ((version * 4 + 4).div_ceil(n - 1) + 1) & !1;
    let mut centers = vec![6];
    for i in (0..n - 1).rev() {
        centers.push(last - i * step);
    }
    centers
}

fn set_fn(dim: usize, r: usize, c: usize, dark: bool, m: &mut [bool], f: &mut [bool]) {
    let idx = r * dim + c;
    m[idx] = dark;
    f[idx] = true;
}

pub(super) fn draw_function_patterns(version: usize, dim: usize, m: &mut [bool], f: &mut [bool]) {
    for i in 0..dim {
        set_fn(dim, 6, i, i.is_multiple_of(2), m, f);
        set_fn(dim, i, 6, i.is_multiple_of(2), m, f);
    }
    for (fr, fc) in [
        (0isize, 0isize),
        (0, dim as isize - 7),
        (dim as isize - 7, 0),
    ] {
        for dy in -1..=7isize {
            for dx in -1..=7isize {
                let (r, c) = (fr + dy, fc + dx);
                if r >= 0 && c >= 0 && (r as usize) < dim && (c as usize) < dim {
                    let dist = (dy - 3).abs().max((dx - 3).abs());
                    set_fn(dim, r as usize, c as usize, dist != 2 && dist != 4, m, f);
                }
            }
        }
    }
    let centers = alignment_centers(version);
    if let (Some(&first), Some(&last)) = (centers.first(), centers.last()) {
        for &ar in &centers {
            for &ac in &centers {
                if (ar == first && ac == first)
                    || (ar == first && ac == last)
                    || (ar == last && ac == first)
                {
                    continue;
                }
                for dy in -2..=2isize {
                    for dx in -2..=2isize {
                        let dist = dy.abs().max(dx.abs());
                        set_fn(
                            dim,
                            (ar as isize + dy) as usize,
                            (ac as isize + dx) as usize,
                            dist != 1,
                            m,
                            f,
                        );
                    }
                }
            }
        }
    }
    draw_format(0, dim, m, f);
    if version >= 7 {
        let bits = version_bits(version);
        for k in 0..18 {
            let dark = ((bits >> k) & 1) != 0;
            let a = k / 3;
            let b = dim - 11 + (k % 3);
            set_fn(dim, b, a, dark, m, f);
            set_fn(dim, a, b, dark, m, f);
        }
    }
}

pub(super) fn format_bits(mask: u8) -> u16 {
    // ECC Level L format indicator is 0b01.
    let data = (0b01u16 << 3) | u16::from(mask & 7);
    let mut rem = data << 10;
    for i in (0..5).rev() {
        if (rem >> (i + 10)) & 1 != 0 {
            rem ^= 0x537 << i;
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

pub(super) fn version_bits(version: usize) -> u32 {
    let data = version as u32;
    let mut rem = data << 12;
    for i in (0..6).rev() {
        if (rem >> (i + 12)) & 1 != 0 {
            rem ^= 0x1f25 << i;
        }
    }
    (data << 12) | rem
}

fn draw_format(mask: u8, dim: usize, m: &mut [bool], f: &mut [bool]) {
    let bits = format_bits(mask);
    let bit = |i: usize| ((bits >> i) & 1) != 0;
    for i in 0..=5 {
        set_fn(dim, 8, i, bit(14 - i), m, f);
    }
    set_fn(dim, 8, 7, bit(8), m, f);
    set_fn(dim, 8, 8, bit(7), m, f);
    set_fn(dim, 7, 8, bit(6), m, f);
    for i in 0..6 {
        set_fn(dim, 5 - i, 8, bit(5 - i), m, f);
    }
    for i in 0..7 {
        set_fn(dim, dim - 1 - i, 8, bit(14 - i), m, f);
    }
    for i in 0..8 {
        set_fn(dim, 8, dim - 8 + i, bit(7 - i), m, f);
    }
    set_fn(dim, dim - 8, 8, true, m, f);
}

fn place_bits(stream: &[u8], dim: usize, m: &mut [bool], f: &[bool]) {
    let total_bits = stream.len() * 8;
    let mut bit_idx = 0usize;
    let mut right = dim as isize - 1;
    let mut upward = true;
    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..dim {
            let r = if upward { dim - 1 - step } else { step };
            for dx in 0..2 {
                let c = (right - dx) as usize;
                let idx = r * dim + c;
                if !f[idx] {
                    let dark = if bit_idx < total_bits {
                        ((stream[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    m[idx] = dark;
                    bit_idx += 1;
                }
            }
        }
        right -= 2;
        upward = !upward;
    }
}

fn mask_bit(mask: u8, r: usize, c: usize) -> bool {
    match mask {
        0 => (r + c).is_multiple_of(2),
        1 => r.is_multiple_of(2),
        2 => c.is_multiple_of(3),
        3 => (r + c).is_multiple_of(3),
        4 => (r / 2 + c / 3).is_multiple_of(2),
        5 => (r * c).is_multiple_of(2) && (r * c).is_multiple_of(3),
        6 => ((r * c) % 2 + (r * c) % 3).is_multiple_of(2),
        _ => ((r + c) % 2 + (r * c) % 3).is_multiple_of(2),
    }
}

fn apply_mask(mask: u8, dim: usize, m: &mut [bool], f: &[bool]) {
    for r in 0..dim {
        for c in 0..dim {
            let idx = r * dim + c;
            if !f[idx] && mask_bit(mask, r, c) {
                m[idx] = !m[idx];
            }
        }
    }
}

fn penalty(dim: usize, m: &[bool]) -> usize {
    let mut score = 0;
    let at = |r: usize, c: usize| m[r * dim + c];

    for r in 0..dim {
        let mut run = 1usize;
        for c in 1..dim {
            if at(r, c) == at(r, c - 1) {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    for c in 0..dim {
        let mut run = 1usize;
        for r in 1..dim {
            if at(r, c) == at(r - 1, c) {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }

    for r in 0..dim - 1 {
        for c in 0..dim - 1 {
            let v = at(r, c);
            if at(r, c + 1) == v && at(r + 1, c) == v && at(r + 1, c + 1) == v {
                score += 3;
            }
        }
    }

    const PAT_A: [bool; 11] = [
        true, false, true, true, true, false, true, false, false, false, false,
    ];
    const PAT_B: [bool; 11] = [
        false, false, false, false, true, false, true, true, true, false, true,
    ];
    for r in 0..dim {
        for c in 0..=dim.saturating_sub(11) {
            if (0..11).all(|k| at(r, c + k) == PAT_A[k])
                || (0..11).all(|k| at(r, c + k) == PAT_B[k])
            {
                score += 40;
            }
        }
    }
    for c in 0..dim {
        for r in 0..=dim.saturating_sub(11) {
            if (0..11).all(|k| at(r + k, c) == PAT_A[k])
                || (0..11).all(|k| at(r + k, c) == PAT_B[k])
            {
                score += 40;
            }
        }
    }

    let total = dim * dim;
    let dark = m.iter().filter(|&&v| v).count();
    score += ((dark * 20).abs_diff(total * 10) / total) * 10;
    score
}

pub(super) fn b64url_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = *chunk.get(1).unwrap_or(&0) as usize;
        let b2 = *chunk.get(2).unwrap_or(&0) as usize;
        out.push(ALPHABET[b0 >> 2] as char);
        out.push(ALPHABET[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[b2 & 0x3f] as char);
        }
    }
    out
}

pub(super) fn b64url_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let val = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 2);
    let (chunks, rem) = bytes.as_chunks::<4>();
    for chunk in chunks {
        let (a, b, c, d) = (
            val(chunk[0])?,
            val(chunk[1])?,
            val(chunk[2])?,
            val(chunk[3])?,
        );
        out.push((a << 2) | (b >> 4));
        out.push((b << 4) | (c >> 2));
        out.push((c << 6) | d);
    }
    match rem {
        [] => {}
        [c0, c1] => {
            let (a, b) = (val(*c0)?, val(*c1)?);
            if (b & 0x0f) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
        }
        [c0, c1, c2] => {
            let (a, b, c) = (val(*c0)?, val(*c1)?, val(*c2)?);
            if (c & 0x03) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        }
        _ => unreachable!(),
    }
    Some(out)
}
