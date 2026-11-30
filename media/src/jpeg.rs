//! Кодировщик JPEG (baseline, 4:2:0, стандартные таблицы Хаффмана).
//!
//! Вход — только пиксели, поэтому в результате нет и не может быть ничего,
//! кроме картинки: ни EXIF, ни XMP, ни ICC, ни миниатюры с исходным кадром.

/// Порядок обхода коэффициентов «зигзагом»: i-й по зигзагу → индекс в блоке 8×8.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57,
    50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

const LUMA_Q: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62, 18, 22,
    37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];

const CHROMA_Q: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

// Стандартные таблицы Хаффмана (ITU T.81, приложение K.3).
pub(crate) const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
pub(crate) const DC_LUMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
pub(crate) const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
pub(crate) const DC_CHROMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
pub(crate) const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
pub(crate) const AC_LUMA_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1,
    0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56,
    0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85,
    0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa,
    0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6,
    0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9,
    0xfa,
];
pub(crate) const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
pub(crate) const AC_CHROMA_VALS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42,
    0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19,
    0x1a, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55,
    0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83,
    0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8,
    0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4,
    0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9,
    0xfa,
];

/// Код Хаффмана для каждого символа: (код, длина). Длина 0 — символа нет.
pub(crate) struct Huffman {
    codes: [(u16, u8); 256],
}

impl Huffman {
    pub(crate) fn new(bits: &[u8; 16], vals: &[u8]) -> Self {
        let mut codes = [(0u16, 0u8); 256];
        let mut code: u16 = 0;
        let mut k = 0;
        for (i, &n) in bits.iter().enumerate() {
            for _ in 0..n {
                codes[vals[k] as usize] = (code, i as u8 + 1);
                code += 1;
                k += 1;
            }
            code <<= 1;
        }
        Self { codes }
    }

    pub(crate) fn get(&self, symbol: u8) -> (u16, u8) {
        self.codes[symbol as usize]
    }
}

struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u8,
}

impl Bits {
    fn put(&mut self, value: u16, len: u8) {
        if len == 0 {
            return;
        }
        self.acc = (self.acc << len) | (u32::from(value) & ((1 << len) - 1));
        self.n += len;
        while self.n >= 8 {
            let b = (self.acc >> (self.n - 8)) as u8;
            self.out.push(b);
            // Байт 0xFF в данных обязан быть «набит» нулём, иначе это маркер.
            if b == 0xFF {
                self.out.push(0);
            }
            self.n -= 8;
        }
        self.acc &= (1 << self.n) - 1;
    }

    fn flush(&mut self) {
        if self.n > 0 {
            let pad = 8 - self.n;
            self.put((1 << pad) - 1, pad);
        }
    }
}

fn quant_table(base: &[u16; 64], quality: u8) -> [u16; 64] {
    let q = u32::from(quality.clamp(1, 100));
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    base.map(|b| ((u32::from(b) * scale + 50) / 100).clamp(1, 255) as u16)
}

/// cos((2x+1)uπ/16) · C(u)/2 — для одномерного DCT.
fn dct_table() -> [[f32; 8]; 8] {
    let mut t = [[0f32; 8]; 8];
    for (u, row) in t.iter_mut().enumerate() {
        let c = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
        for (x, v) in row.iter_mut().enumerate() {
            *v = c / 2.0 * (((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI) / 16.0).cos();
        }
    }
    t
}

fn size_of(v: i32) -> u8 {
    (32 - v.unsigned_abs().leading_zeros()) as u8
}

fn bits_of(v: i32, size: u8) -> u16 {
    if v < 0 {
        (v - 1) as u16 & ((1u32 << size) - 1) as u16
    } else {
        v as u16
    }
}

struct Encoder {
    dct: [[f32; 8]; 8],
    tables: [[u16; 64]; 2],
    dc: [Huffman; 2],
    ac: [Huffman; 2],
    bits: Bits,
}

impl Encoder {
    /// Блок 8×8 (уже со сдвигом −128) → коэффициенты в бит-поток. Возвращает новый DC.
    fn block(&mut self, data: &[f32; 64], table: usize, prev_dc: i32) -> i32 {
        let t = &self.dct;
        let mut tmp = [0f32; 64];
        for y in 0..8 {
            for u in 0..8 {
                let mut s = 0.0;
                for x in 0..8 {
                    s += t[u][x] * data[y * 8 + x];
                }
                tmp[y * 8 + u] = s;
            }
        }
        let mut coef = [0i32; 64];
        let q = &self.tables[table];
        for v in 0..8 {
            for u in 0..8 {
                let mut s = 0.0;
                for y in 0..8 {
                    s += t[v][y] * tmp[y * 8 + u];
                }
                let i = v * 8 + u;
                coef[i] = (s / f32::from(q[i])).round() as i32;
            }
        }

        let dc = coef[0];
        let diff = dc - prev_dc;
        let size = size_of(diff);
        let (code, len) = self.dc[table].get(size);
        self.bits.put(code, len);
        self.bits.put(bits_of(diff, size), size);

        let mut run = 0u8;
        for &zz in &ZIGZAG[1..] {
            let v = coef[zz];
            if v == 0 {
                run += 1;
                continue;
            }
            while run >= 16 {
                let (code, len) = self.ac[table].get(0xF0);
                self.bits.put(code, len);
                run -= 16;
            }
            // В baseline у коэффициента не больше 10 бит; при обычном качестве больше и не бывает.
            let v = v.clamp(-1023, 1023);
            let size = size_of(v);
            let (code, len) = self.ac[table].get((run << 4) | size);
            self.bits.put(code, len);
            self.bits.put(bits_of(v, size), size);
            run = 0;
        }
        if run > 0 {
            let (code, len) = self.ac[table].get(0x00);
            self.bits.put(code, len);
        }
        dc
    }
}

fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) {
    out.extend_from_slice(&[0xFF, marker]);
    out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(body);
}

fn dht(out: &mut Vec<u8>, class_id: u8, bits: &[u8; 16], vals: &[u8]) {
    let mut body = vec![class_id];
    body.extend_from_slice(bits);
    body.extend_from_slice(vals);
    segment(out, 0xC4, &body);
}

/// RGBA (`w`×`h`, 4 байта на точку) → JPEG. Прозрачное ложится на белое.
pub fn encode_rgba(rgba: &[u8], w: u32, h: u32, quality: u8) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    assert!(w > 0 && h > 0 && w <= 0xFFFF && h <= 0xFFFF && rgba.len() >= w * h * 4, "размер не сходится с данными");

    // Полноразмерные Y и Cb/Cr, потом — средние по 2×2 для цвета.
    let mut ys = vec![0f32; w * h];
    let mut cbs = vec![0f32; w * h];
    let mut crs = vec![0f32; w * h];
    for i in 0..w * h {
        let a = f32::from(rgba[i * 4 + 3]) / 255.0;
        let over = |c: u8| f32::from(c) * a + 255.0 * (1.0 - a);
        let (r, g, b) = (over(rgba[i * 4]), over(rgba[i * 4 + 1]), over(rgba[i * 4 + 2]));
        ys[i] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
        cbs[i] = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
        crs[i] = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
    }

    let mut out = Vec::with_capacity(w * h / 4 + 1024);
    out.extend_from_slice(&[0xFF, 0xD8]);
    // JFIF без плотности (соотношение 1:1) — только чтобы любой просмотрщик понял файл.
    segment(&mut out, 0xE0, &[b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);

    let tables = [quant_table(&LUMA_Q, quality), quant_table(&CHROMA_Q, quality)];
    for (id, t) in tables.iter().enumerate() {
        let mut body = vec![id as u8];
        body.extend(ZIGZAG.iter().map(|&i| t[i] as u8));
        segment(&mut out, 0xDB, &body);
    }
    let mut sof = vec![8];
    sof.extend_from_slice(&(h as u16).to_be_bytes());
    sof.extend_from_slice(&(w as u16).to_be_bytes());
    sof.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    segment(&mut out, 0xC0, &sof);
    dht(&mut out, 0x00, &DC_LUMA_BITS, &DC_LUMA_VALS);
    dht(&mut out, 0x10, &AC_LUMA_BITS, &AC_LUMA_VALS);
    dht(&mut out, 0x01, &DC_CHROMA_BITS, &DC_CHROMA_VALS);
    dht(&mut out, 0x11, &AC_CHROMA_BITS, &AC_CHROMA_VALS);
    segment(&mut out, 0xDA, &[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    let mut enc = Encoder {
        dct: dct_table(),
        tables,
        dc: [Huffman::new(&DC_LUMA_BITS, &DC_LUMA_VALS), Huffman::new(&DC_CHROMA_BITS, &DC_CHROMA_VALS)],
        ac: [Huffman::new(&AC_LUMA_BITS, &AC_LUMA_VALS), Huffman::new(&AC_CHROMA_BITS, &AC_CHROMA_VALS)],
        bits: Bits { out: Vec::with_capacity(w * h / 3), acc: 0, n: 0 },
    };

    // За краем картинки повторяем крайние точки.
    let at = |plane: &[f32], x: usize, y: usize| plane[y.min(h - 1) * w + x.min(w - 1)];
    let (mut dy, mut dcb, mut dcr) = (0, 0, 0);
    let mut block = [0f32; 64];
    for my in (0..h).step_by(16) {
        for mx in (0..w).step_by(16) {
            for (bx, by) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
                for y in 0..8 {
                    for x in 0..8 {
                        block[y * 8 + x] = at(&ys, mx + bx + x, my + by + y);
                    }
                }
                dy = enc.block(&block, 0, dy);
            }
            for (plane, prev) in [(&cbs, &mut dcb), (&crs, &mut dcr)] {
                for y in 0..8 {
                    for x in 0..8 {
                        let (sx, sy) = (mx + 2 * x, my + 2 * y);
                        block[y * 8 + x] =
                            (at(plane, sx, sy) + at(plane, sx + 1, sy) + at(plane, sx, sy + 1) + at(plane, sx + 1, sy + 1)) / 4.0;
                    }
                }
                *prev = enc.block(&block, 1, *prev);
            }
        }
    }
    enc.bits.flush();
    out.extend_from_slice(&enc.bits.out);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Таблицы Хаффмана из стандарта переписаны руками — проверяем, что в них есть
    /// каждый символ, который может понадобиться, и ровно один раз.
    #[test]
    fn huffman_tables_cover_every_symbol() {
        for (bits, vals) in [(&AC_LUMA_BITS, &AC_LUMA_VALS[..]), (&AC_CHROMA_BITS, &AC_CHROMA_VALS[..])] {
            assert_eq!(bits.iter().map(|&b| b as usize).sum::<usize>(), vals.len());
            let mut want: Vec<u8> = vec![0x00, 0xF0];
            for run in 0..16u8 {
                for size in 1..=10u8 {
                    want.push((run << 4) | size);
                }
            }
            let mut got = vals.to_vec();
            got.sort_unstable();
            want.sort_unstable();
            assert_eq!(got, want);
            let h = Huffman::new(bits, vals);
            assert!(want.iter().all(|&s| h.get(s).1 > 0));
        }
        for (bits, vals) in [(&DC_LUMA_BITS, &DC_LUMA_VALS[..]), (&DC_CHROMA_BITS, &DC_CHROMA_VALS[..])] {
            assert_eq!(bits.iter().map(|&b| b as usize).sum::<usize>(), vals.len());
        }
    }

    #[test]
    fn bit_writer_stuffs_ff() {
        let mut b = Bits { out: vec![], acc: 0, n: 0 };
        b.put(0xFF, 8);
        b.put(0b1, 1);
        b.flush();
        assert_eq!(b.out, vec![0xFF, 0x00, 0xFF, 0x00]);
    }
}
