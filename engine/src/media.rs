//! Части фото и видео.
//!
//! Файл режется на части по [`MEDIA_CHUNK`] байт. Каждая часть — отдельный пакет
//! на релее, такого же размера, как самое большое сообщение (верхняя корзина
//! дополнения), и снаружи от сообщения не отличается.
//!
//! Части **не** идут через Olm: двойной храповик хранит ограниченное число
//! пропущенных ключей, а сотни частей приходят с релеев вразнобой (время событий
//! нарочно сдвинуто) — Olm потерял бы их. Поэтому у файла свой случайный ключ, он
//! едет в Olm-сообщении вместе с описанием файла, а части шифруются им
//! (XChaCha20-Poly1305, nonce из номера части). Ключ знают только двое.
//!
//! Тело пакета-части: `[0x42][id файла: 16][номер: u32][шифротекст]`. Olm-пакеты
//! начинаются с 0x00 или 0x01, так что спутать нельзя.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use opal_core::padding::{unpad, BUCKETS};
use rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;

pub(crate) use opal_store::MEDIA_CHUNK;

/// Первый байт пакета-части.
pub(crate) const BLOB: u8 = 0x42;

fn nonce(id: &[u8; 16], index: u32) -> XNonce {
    let mut n = [0u8; 24];
    n[..16].copy_from_slice(id);
    n[16..20].copy_from_slice(&index.to_be_bytes());
    XNonce::from(n)
}

fn aad(id: &[u8; 16], index: u32, chunks: u32) -> Vec<u8> {
    let mut a = b"opal/v1/media".to_vec();
    a.extend_from_slice(id);
    a.extend_from_slice(&index.to_be_bytes());
    a.extend_from_slice(&chunks.to_be_bytes());
    a
}

/// Часть файла → шифротекст (дополненный до полной корзины: последняя часть
/// весит столько же, сколько остальные).
pub(crate) fn seal(key: &[u8; 32], id: &[u8; 16], index: u32, chunks: u32, data: &[u8]) -> Vec<u8> {
    // Формат дополнения ядра ([длина][данные][шум]), но всегда до самой большой корзины.
    assert!(data.len() <= MEDIA_CHUNK as usize, "часть больше корзины");
    let mut padded = Zeroizing::new(vec![0u8; BUCKETS[BUCKETS.len() - 1]]);
    padded[..4].copy_from_slice(&(data.len() as u32).to_be_bytes());
    padded[4..4 + data.len()].copy_from_slice(data);
    OsRng.fill_bytes(&mut padded[4 + data.len()..]);
    XChaCha20Poly1305::new(key.into())
        .encrypt(&nonce(id, index), Payload { msg: &padded, aad: &aad(id, index, chunks) })
        .expect("шифрование в памяти не падает")
}

/// Обратное к [`seal`]. `None` — часть подделана или от другого файла.
pub(crate) fn open(key: &[u8; 32], id: &[u8; 16], index: u32, chunks: u32, sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let padded = Zeroizing::new(
        XChaCha20Poly1305::new(key.into()).decrypt(&nonce(id, index), Payload { msg: sealed, aad: &aad(id, index, chunks) }).ok()?,
    );
    Some(Zeroizing::new(unpad(&padded).ok()?.to_vec()))
}

/// Тело пакета для релея.
pub(crate) fn body(id: &[u8; 16], index: u32, sealed: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(21 + sealed.len());
    out.push(BLOB);
    out.extend_from_slice(id);
    out.extend_from_slice(&index.to_be_bytes());
    out.extend_from_slice(sealed);
    out
}

/// Пакет-часть? → (id файла, номер, шифротекст).
pub(crate) fn parse(body: &[u8]) -> Option<([u8; 16], u32, &[u8])> {
    let (&kind, rest) = body.split_first()?;
    if kind != BLOB || rest.len() < 20 {
        return None;
    }
    let id: [u8; 16] = rest[..16].try_into().ok()?;
    let index = u32::from_be_bytes(rest[16..20].try_into().ok()?);
    Some((id, index, &rest[20..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_roundtrip_and_look_alike() {
        let (key, id) = ([3u8; 32], [4u8; 16]);
        let full = vec![7u8; MEDIA_CHUNK as usize];
        let a = seal(&key, &id, 0, 2, &full);
        let b = seal(&key, &id, 1, 2, b"tail");
        assert_eq!(a.len(), b.len(), "последняя часть не выдаёт размер файла");
        assert_eq!(open(&key, &id, 0, 2, &a).unwrap().as_slice(), &full[..]);
        assert_eq!(open(&key, &id, 1, 2, &b).unwrap().as_slice(), b"tail");
        assert!(open(&key, &id, 0, 2, &b).is_none(), "часть не подставить на чужое место");
        assert!(open(&key, &id, 1, 3, &b).is_none(), "число частей тоже проверяется");
        assert!(open(&[0; 32], &id, 1, 2, &b).is_none());

        let packet = body(&id, 1, &b);
        assert_eq!(parse(&packet), Some((id, 1, &b[..])));
        assert!(packet.len() < 65_535, "влезает в NIP-44: {}", packet.len());
        assert_eq!(parse(&[0x01, 2, 3]), None);
    }
}
