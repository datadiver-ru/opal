//! Дополнение пакетов до фиксированного размера.
//!
//! Релей и сеть видят только длину пакета. Если длины разные, по ним можно
//! отличить «привет» от фотографии или подтверждения доставки. Поэтому каждое
//! сообщение перед шифрованием дополняется до одной из немногих «корзин».
//!
//! Формат: `[длина полезных данных: u32 big-endian][данные][случайные байты]`.
//! Случайные (а не нулевые) байты — на случай, если шифр когда-нибудь окажется
//! без полной защиты длины: нули сжимаются и выделяются, шум — нет.

use rand_core::{OsRng, RngCore};
use thiserror::Error;

/// Размеры корзин в байтах (вместе с 4-байтовым заголовком длины).
///
/// Верхняя — 40 000, а не 64 КиБ: событие на релее — это JSON, где пакет лежит
/// в base64 (+⅓), а распространённые релеи (strfry) по умолчанию не принимают
/// события больше 64 КиБ. 40 000 байт с накладными Olm и NIP-44 дают событие
/// около 55 КиБ — с запасом.
pub const BUCKETS: [usize; 4] = [1024, 4096, 16 * 1024, 40_000];

/// Корзины общего содержимого события на несколько устройств (`device::seal_content`).
/// Верхняя меньше: рядом в том же событии лежат копии ключа для каждого устройства
/// (до пяти по ~1,2 КБ), а всё тело должно уложиться в 40 960 байт — дальше NIP-44
/// дополняет до 49 152, и событие перестаёт пролезать в 64 КиБ.
pub const SHARED_BUCKETS: [usize; 4] = [1024, 4096, 16 * 1024, 34_000];

/// Прежняя верхняя корзина (до 20.11.2026). Такие пакеты ещё снимаются
/// [`unpad`], но больше не создаются: релеи их не пропускали.
const LEGACY_TOP: usize = 60 * 1024;

const HEADER: usize = 4;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PaddingError {
    #[error("сообщение слишком большое: {0} байт, максимум {max}", max = max_payload())]
    TooLarge(usize),
    #[error("пакет повреждён: неверная длина")]
    Malformed,
}

/// Наибольший объём полезных данных, который помещается в самую большую корзину.
pub const fn max_payload() -> usize {
    BUCKETS[BUCKETS.len() - 1] - HEADER
}

/// Подбирает наименьшую корзину, в которую помещаются данные.
pub fn bucket_for(payload_len: usize) -> Option<usize> {
    BUCKETS.iter().copied().find(|b| payload_len + HEADER <= *b)
}

/// Дополняет данные до размера корзины.
pub fn pad(payload: &[u8]) -> Result<Vec<u8>, PaddingError> {
    pad_in(payload, &BUCKETS)
}

/// Дополняет данные до наименьшей подходящей из `buckets`.
pub fn pad_in(payload: &[u8], buckets: &[usize]) -> Result<Vec<u8>, PaddingError> {
    let size = buckets.iter().copied().find(|b| payload.len() + HEADER <= *b).ok_or(PaddingError::TooLarge(payload.len()))?;
    let mut out = vec![0u8; size];
    out[..HEADER].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    out[HEADER..HEADER + payload.len()].copy_from_slice(payload);
    OsRng.fill_bytes(&mut out[HEADER + payload.len()..]);
    Ok(out)
}

/// Снимает дополнение. Принимает только пакеты ровно размера одной из корзин.
pub fn unpad(packet: &[u8]) -> Result<&[u8], PaddingError> {
    if !BUCKETS.contains(&packet.len()) && packet.len() != LEGACY_TOP {
        return Err(PaddingError::Malformed);
    }
    strip(packet)
}

/// Снимает дополнение пакета размера одной из `buckets`.
pub fn unpad_in<'a>(packet: &'a [u8], buckets: &[usize]) -> Result<&'a [u8], PaddingError> {
    if !buckets.contains(&packet.len()) {
        return Err(PaddingError::Malformed);
    }
    strip(packet)
}

fn strip(packet: &[u8]) -> Result<&[u8], PaddingError> {
    let len = u32::from_be_bytes(packet[..HEADER].try_into().expect("4 байта")) as usize;
    if len > packet.len() - HEADER {
        return Err(PaddingError::Malformed);
    }
    Ok(&packet[HEADER..HEADER + len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_various_sizes() {
        for len in [0, 1, 100, 1020, 1021, 4092, 4093, 16_380, 16_381, 39_000, max_payload()] {
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let packet = pad(&data).unwrap();
            assert!(BUCKETS.contains(&packet.len()), "длина {len} -> {}", packet.len());
            assert_eq!(unpad(&packet).unwrap(), &data[..]);
        }
    }

    #[test]
    fn same_bucket_hides_length() {
        assert_eq!(pad(b"hi").unwrap().len(), pad(&[7u8; 900]).unwrap().len());
    }

    #[test]
    fn too_large_is_rejected() {
        let data = vec![0u8; max_payload() + 1];
        assert_eq!(pad(&data), Err(PaddingError::TooLarge(max_payload() + 1)));
    }

    #[test]
    fn malformed_is_rejected() {
        assert_eq!(unpad(&[0u8; 100]), Err(PaddingError::Malformed));
        let mut bad = vec![0u8; 1024];
        bad[..4].copy_from_slice(&5000u32.to_be_bytes());
        assert_eq!(unpad(&bad), Err(PaddingError::Malformed));
    }

    #[test]
    fn legacy_top_bucket_still_opens() {
        let mut old = vec![0u8; 60 * 1024];
        old[..4].copy_from_slice(&3u32.to_be_bytes());
        old[4..7].copy_from_slice(b"abc");
        assert_eq!(unpad(&old).unwrap(), b"abc");
    }

    #[test]
    fn padding_is_random_not_zero() {
        let a = pad(b"x").unwrap();
        let b = pad(b"x").unwrap();
        assert_ne!(a[5..], b[5..]);
    }
}
