//! Уменьшение картинки усреднением по площади (без «лесенки» и муара).

/// Уменьшает RGBA так, чтобы большая сторона была не больше `max_side`.
/// Если картинка и так меньше — возвращает копию.
pub fn scale_rgba(rgba: &[u8], w: u32, h: u32, max_side: u32) -> (Vec<u8>, u32, u32) {
    let side = w.max(h);
    if side <= max_side {
        return (rgba.to_vec(), w, h);
    }
    let nw = ((u64::from(w) * u64::from(max_side) + u64::from(side) / 2) / u64::from(side)).max(1) as u32;
    let nh = ((u64::from(h) * u64::from(max_side) + u64::from(side) / 2) / u64::from(side)).max(1) as u32;
    let (w, h, nw_, nh_) = (w as usize, h as usize, nw as usize, nh as usize);

    // Для каждой новой точки — прямоугольник исходных точек, которые в неё попадают.
    let span = |i: usize, n: usize, of: usize| {
        let a = i * of / n;
        let b = ((i + 1) * of / n).max(a + 1).min(of);
        (a, b)
    };
    let mut out = vec![0u8; nw_ * nh_ * 4];
    for oy in 0..nh_ {
        let (y0, y1) = span(oy, nh_, h);
        for ox in 0..nw_ {
            let (x0, x1) = span(ox, nw_, w);
            let mut acc = [0u32; 4];
            for y in y0..y1 {
                let row = &rgba[(y * w + x0) * 4..(y * w + x1) * 4];
                for px in row.chunks_exact(4) {
                    for c in 0..4 {
                        acc[c] += u32::from(px[c]);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let o = (oy * nw_ + ox) * 4;
            for c in 0..4 {
                out[o + c] = ((acc[c] + n / 2) / n) as u8;
            }
        }
    }
    (out, nw, nh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_aspect_and_averages() {
        let rgba: Vec<u8> = (0..4000 * 3000).flat_map(|_| [200, 100, 50, 255]).collect();
        let (out, w, h) = scale_rgba(&rgba, 4000, 3000, 1600);
        assert_eq!((w, h), (1600, 1200));
        assert_eq!(out.len(), 1600 * 1200 * 4);
        assert_eq!(&out[..4], &[200, 100, 50, 255]);
        let (_, w, h) = scale_rgba(&rgba[..100 * 50 * 4], 100, 50, 1600);
        assert_eq!((w, h), (100, 50));
    }
}
