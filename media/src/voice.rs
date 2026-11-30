//! Голосовые сообщения: речь 16 кГц моно, сжатая IMA ADPCM (4 бита на отсчёт,
//! около 8 КБ в секунду — минута весит примерно 480 КБ).
//!
//! Кодек простой и свой: никаких внешних библиотек, одинаково на телефоне и
//! компьютере. Приложение записывает PCM (16 бит), здесь он сжимается; для
//! проигрывания — обратно в WAV, прямо в памяти, без временных файлов.
//!
//! Формат: `"OPV1"` `[частота: u32]` `[отсчётов: u32]` `[первый отсчёт: i16]`
//! `[индекс шага: u8]` `[0]` и дальше по два отсчёта в байте (младшие 4 бита — первый).

use crate::MediaError;

const MAGIC: &[u8; 4] = b"OPV1";
const HEADER: usize = 16;

/// Частота записи, которую ждём от приложения.
pub const RATE: u32 = 16_000;

/// Самое длинное голосовое — 5 минут.
pub const MAX_SECONDS: u32 = 5 * 60;

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130,
    143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282,
    1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const INDEX: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

struct State {
    predicted: i32,
    index: i32,
}

impl State {
    /// Восстановить отсчёт по коду (одинаково у кодера и декодера).
    fn step(&mut self, code: u8) -> i16 {
        let step = STEPS[self.index as usize];
        let mut diff = step >> 3;
        if code & 4 != 0 {
            diff += step;
        }
        if code & 2 != 0 {
            diff += step >> 1;
        }
        if code & 1 != 0 {
            diff += step >> 2;
        }
        self.predicted = if code & 8 != 0 { self.predicted - diff } else { self.predicted + diff }.clamp(-32768, 32767);
        self.index = (self.index + INDEX[code as usize]).clamp(0, 88);
        self.predicted as i16
    }

    fn encode(&mut self, sample: i16) -> u8 {
        let step = STEPS[self.index as usize];
        let mut diff = i32::from(sample) - self.predicted;
        let mut code = 0u8;
        if diff < 0 {
            code = 8;
            diff = -diff;
        }
        let mut s = step;
        if diff >= s {
            code |= 4;
            diff -= s;
        }
        s >>= 1;
        if diff >= s {
            code |= 2;
            diff -= s;
        }
        s >>= 1;
        if diff >= s {
            code |= 1;
        }
        self.step(code);
        code
    }
}

/// Сжать запись: `pcm` — отсчёты 16 бит little-endian, моно, частота `rate`.
pub fn encode(pcm: &[u8], rate: u32) -> Result<Vec<u8>, MediaError> {
    if !(8_000..=48_000).contains(&rate) || pcm.len() < 4 || pcm.len() % 2 != 0 {
        return Err(MediaError::Malformed);
    }
    let samples: Vec<i16> = pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    if samples.len() as u64 > u64::from(rate) * u64::from(MAX_SECONDS) {
        return Err(MediaError::TooLarge);
    }
    let mut out = Vec::with_capacity(HEADER + samples.len() / 2 + 1);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    out.extend_from_slice(&samples[0].to_le_bytes());
    out.push(0);
    out.push(0);
    let mut st = State { predicted: i32::from(samples[0]), index: 0 };
    for pair in samples[1..].chunks(2) {
        let lo = st.encode(pair[0]);
        let hi = pair.get(1).map_or(0, |s| st.encode(*s));
        out.push(lo | (hi << 4));
    }
    Ok(out)
}

/// Сколько столбиков в «волне» голосового.
pub const BARS: usize = 48;

/// «Волна» для пузыря: громкость по [`BARS`] отрезкам, 0..=255.
pub fn waveform(pcm: &[u8]) -> Vec<u8> {
    let samples: Vec<i32> = pcm.chunks_exact(2).map(|b| i32::from(i16::from_le_bytes([b[0], b[1]])).abs()).collect();
    if samples.is_empty() {
        return vec![0; BARS];
    }
    let peaks: Vec<i32> = (0..BARS)
        .map(|i| {
            let a = i * samples.len() / BARS;
            let b = ((i + 1) * samples.len() / BARS).max(a + 1).min(samples.len());
            samples[a.min(samples.len() - 1)..b].iter().copied().max().unwrap_or(0)
        })
        .collect();
    let top = peaks.iter().copied().max().unwrap_or(0).max(1);
    peaks.iter().map(|p| (p * 255 / top) as u8).collect()
}

/// Голосовое ли это (по заголовку).
pub fn is_voice(data: &[u8]) -> bool {
    data.len() >= HEADER && &data[..4] == MAGIC
}

/// Длительность в миллисекундах.
pub fn duration_ms(data: &[u8]) -> Option<u32> {
    let (rate, n) = header(data)?;
    Some((u64::from(n) * 1000 / u64::from(rate)) as u32)
}

fn header(data: &[u8]) -> Option<(u32, u32)> {
    if !is_voice(data) {
        return None;
    }
    let rate = u32::from_le_bytes(data[4..8].try_into().ok()?);
    let n = u32::from_le_bytes(data[8..12].try_into().ok()?);
    let fits = n > 0 && (8_000..=48_000).contains(&rate) && u64::from(n) <= u64::from(rate) * u64::from(MAX_SECONDS);
    // Отсчётов не больше, чем закодировано (первый — в заголовке, дальше по два в байте).
    (fits && (n as usize - 1).div_ceil(2) <= data.len() - HEADER).then_some((rate, n))
}

/// Раскодировать в отсчёты 16 бит.
pub fn decode(data: &[u8]) -> Result<(u32, Vec<i16>), MediaError> {
    let (rate, n) = header(data).ok_or(MediaError::Malformed)?;
    let first = i16::from_le_bytes([data[12], data[13]]);
    let index = i32::from(data[14]).clamp(0, 88);
    let mut st = State { predicted: i32::from(first), index };
    let mut out = Vec::with_capacity(n as usize);
    out.push(first);
    'all: for b in &data[HEADER..] {
        for code in [b & 0x0F, b >> 4] {
            if out.len() == n as usize {
                break 'all;
            }
            out.push(st.step(code));
        }
    }
    Ok((rate, out))
}

/// WAV (PCM 16 бит моно) для проигрывания.
pub fn to_wav(data: &[u8]) -> Result<Vec<u8>, MediaError> {
    let (rate, samples) = decode(data)?;
    let bytes = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f32) -> Vec<u8> {
        let n = (RATE as f32 * seconds) as usize;
        (0..n)
            .flat_map(|i| {
                let t = i as f32 / RATE as f32;
                let s = (t * 440.0 * std::f32::consts::TAU).sin() * 8000.0 + (t * 1200.0 * std::f32::consts::TAU).sin() * 3000.0;
                (s as i16).to_le_bytes()
            })
            .collect()
    }

    #[test]
    fn roundtrip_is_close_and_small() {
        let pcm = tone(1.5);
        let v = encode(&pcm, RATE).unwrap();
        assert!(is_voice(&v));
        assert_eq!(duration_ms(&v), Some(1500));
        assert!(v.len() < pcm.len() / 3, "сжатие примерно вчетверо: {} из {}", v.len(), pcm.len());
        let (rate, back) = decode(&v).unwrap();
        assert_eq!((rate, back.len()), (RATE, pcm.len() / 2));
        // Ошибка ADPCM на гладком сигнале мала по сравнению с громкостью.
        let err: f64 = pcm
            .chunks_exact(2)
            .zip(&back)
            .skip(100)
            .map(|(a, b)| (f64::from(i16::from_le_bytes([a[0], a[1]])) - f64::from(*b)).abs())
            .sum::<f64>()
            / back.len() as f64;
        assert!(err < 400.0, "средняя ошибка {err}");
        let wav = to_wav(&v).unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(wav.len(), 44 + back.len() * 2);
        let w = waveform(&pcm);
        assert_eq!(w.len(), BARS);
        assert_eq!(w.iter().max(), Some(&255));
        assert_eq!(waveform(&[]), vec![0; BARS]);
    }

    #[test]
    fn rejects_garbage_and_too_long() {
        assert!(encode(&[], RATE).is_err());
        assert!(encode(&[1, 2, 3], RATE).is_err());
        assert!(encode(&vec![0; (RATE * (MAX_SECONDS + 1) * 2) as usize], RATE).is_err());
        assert!(decode(b"OPV1").is_err());
        let mut v = encode(&tone(0.2), RATE).unwrap();
        v[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&v).is_err(), "больше отсчётов, чем данных");
        v.truncate(20);
        assert!(decode(&v).is_err());
    }
}
