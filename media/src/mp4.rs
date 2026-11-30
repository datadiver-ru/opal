//! Чистка метаданных в MP4 / MOV, не трогая сам видеопоток.
//!
//! Телефон кладёт в видео место съёмки (`©xyz`, `com.apple.quicktime.location…`),
//! модель, дату, версию прошивки — в боксы `udta`, `meta`, `uuid` (XMP) и в
//! служебные боксы производителей. Время создания лежит ещё и в `mvhd`, `tkhd`, `mdhd`.
//!
//! Боксы не вырезаются, а **превращаются в `free` и заполняются нулями**: размеры
//! и смещения не меняются, поэтому таблицы смещений кадров (`stco`/`co64`) остаются
//! верными и файл не нужно пересобирать.

use crate::MediaError;

/// Боксы верхнего уровня, нужные для воспроизведения. Всё остальное зачищается.
const KEEP_TOP: [&[u8; 4]; 10] = [b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"moof", b"mfra", b"styp", b"sidx"];

/// Контейнеры внутри `moov`, в которые надо зайти.
const DESCEND: [&[u8; 4]; 3] = [b"trak", b"mdia", b"edts"];

/// Что зачищается внутри `moov`, `trak`, `mdia`.
const DROP_INNER: [&[u8; 4]; 4] = [b"udta", b"meta", b"uuid", b"\xa9xyz"];

struct BoxAt {
    start: usize,
    header: usize,
    end: usize,
    kind: [u8; 4],
}

fn boxes(data: &[u8], from: usize, to: usize) -> Result<Vec<BoxAt>, MediaError> {
    let mut out = Vec::new();
    let mut at = from;
    while at < to {
        if to - at < 8 {
            return Err(MediaError::Malformed);
        }
        let size32 = u32::from_be_bytes(data[at..at + 4].try_into().expect("4")) as u64;
        let kind: [u8; 4] = data[at + 4..at + 8].try_into().expect("4");
        let (size, header) = match size32 {
            0 => ((to - at) as u64, 8),
            1 => {
                if to - at < 16 {
                    return Err(MediaError::Malformed);
                }
                (u64::from_be_bytes(data[at + 8..at + 16].try_into().expect("8")), 16)
            }
            n => (n, 8),
        };
        if size < header as u64 || size > (to - at) as u64 {
            return Err(MediaError::Malformed);
        }
        let end = at + size as usize;
        out.push(BoxAt { start: at, header, end, kind });
        at = end;
    }
    Ok(out)
}

/// Бокс → `free`, содержимое — нули. Размер (и 64-битный размер, если он есть) сохраняется.
fn blank(data: &mut [u8], b: &BoxAt) {
    data[b.start + 4..b.start + 8].copy_from_slice(b"free");
    data[b.start + b.header..b.end].fill(0);
}

/// `mvhd`/`tkhd`/`mdhd`: версия 0 — время создания и изменения по 4 байта, версия 1 — по 8.
fn zero_times(data: &mut [u8], b: &BoxAt) {
    let body = b.start + b.header;
    if b.end <= body {
        return;
    }
    let len = if data[body] == 1 { 16 } else { 8 };
    let from = body + 4;
    if from + len <= b.end {
        data[from..from + len].fill(0);
    }
}

fn clean_inside(data: &mut [u8], from: usize, to: usize, depth: u8) -> Result<(), MediaError> {
    if depth > 8 {
        return Err(MediaError::Malformed);
    }
    for b in boxes(data, from, to)? {
        let kind = &b.kind;
        if DROP_INNER.contains(&kind) {
            blank(data, &b);
        } else if [b"mvhd", b"tkhd", b"mdhd"].contains(&kind) {
            zero_times(data, &b);
        } else if DESCEND.contains(&kind) {
            clean_inside(data, b.start + b.header, b.end, depth + 1)?;
        }
    }
    Ok(())
}

/// Чистит видео на месте. Принимает только MP4/MOV (первый бокс — `ftyp`).
pub fn clean(data: &mut [u8]) -> Result<(), MediaError> {
    // Верхний уровень разбираем до первого непонятного места: некоторые телефоны
    // дописывают в конец файла свой «хвост» не в виде бокса. Его просто обнуляем.
    let mut top = Vec::new();
    let mut tail = None;
    let mut at = 0;
    while at < data.len() {
        match first_box(data, at) {
            Some(b) => {
                at = b.end;
                top.push(b);
            }
            None => {
                tail = Some(at);
                break;
            }
        }
    }
    if top.first().map(|b| &b.kind) != Some(b"ftyp") {
        return Err(MediaError::NotMp4);
    }
    if !top.iter().any(|b| &b.kind == b"moov") || !top.iter().any(|b| &b.kind == b"mdat") {
        return Err(MediaError::Malformed);
    }
    for b in &top {
        if &b.kind == b"moov" {
            clean_inside(data, b.start + b.header, b.end, 0)?;
        } else if !KEEP_TOP.contains(&&b.kind) {
            blank(data, b);
        }
    }
    if let Some(t) = tail {
        data[t..].fill(0);
    }
    Ok(())
}

fn first_box(data: &[u8], at: usize) -> Option<BoxAt> {
    let to = data.len();
    if to - at < 8 {
        return None;
    }
    let size32 = u32::from_be_bytes(data[at..at + 4].try_into().ok()?) as u64;
    let kind: [u8; 4] = data[at + 4..at + 8].try_into().ok()?;
    if !kind.iter().all(|c| c.is_ascii_graphic() || *c == b' ' || *c == 0xa9) {
        return None;
    }
    let (size, header) = match size32 {
        0 => ((to - at) as u64, 8),
        1 if to - at >= 16 => (u64::from_be_bytes(data[at + 8..at + 16].try_into().ok()?), 16),
        1 => return None,
        n => (n, 8),
    };
    if size < header as u64 || size > (to - at) as u64 {
        return None;
    }
    Some(BoxAt { start: at, header, end: at + size as usize, kind })
}
