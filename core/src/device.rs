//! Несколько устройств у одного человека.
//!
//! Главное устройство (где камень создан) привязывает к себе новые, а
//! собеседникам их представляет. У каждого устройства своя сессия Olm с каждым
//! устройством собеседника. Адреса пары общие, поэтому одно событие несёт
//! копии для всех устройств получателя. Само сообщение в событии одно —
//! зашифровано случайным ключом, а Olm-копии несут только этот ключ:
//!
//! ```text
//! 0x80 [метка отправителя: 8] [n: u8] n × ([метка получателя: 8] [len: u16] [Olm(ключ)])
//!      [nonce: 24] [XChaCha20-Poly1305(дополненное сообщение)]
//! ```
//!
//! Метка — 8 байт от HKDF(секрет пары, ключ устройства, сутки). По ней получатель
//! находит свою копию и сессию отправителя, не перебирая все. Релей без секрета
//! пары метки не связывает ни с ключами, ни между сутками.
//!
//! Пока у обеих сторон по одному устройству, события идут старым телом Olm
//! (`[тип 0|1][шифротекст]`): так переписка с прежними версиями не ломается.
//! Первый байт 0x80 старые версии не разбирают и молча пропускают.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand_core::{OsRng, RngCore};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::address::{epoch_of, DEFAULT_EPOCH_SECS};
use crate::error::{CoreError, Result};
use crate::padding::{pad_in, unpad_in, SHARED_BUCKETS};

/// Первый байт тела на несколько устройств.
pub const MULTI: u8 = 0x80;

/// Сколько устройств может быть у человека (главное и связанные).
pub const MAX_DEVICES: usize = 5;

/// Привязка живёт недолго: QR показывают, держа оба устройства в руках.
pub const LINK_TTL_SECS: u64 = 10 * 60;

pub type Tag = [u8; 8];

/// Метка устройства в паре на сутки `epoch`.
pub(crate) fn tag(secret: &[u8; 32], device: &[u8; 32], epoch: u64) -> Tag {
    let hk = Hkdf::<Sha256>::new(Some(b"opal/v1/device-tag"), secret);
    let mut info = [0u8; 40];
    info[..32].copy_from_slice(device);
    info[32..].copy_from_slice(&epoch.to_be_bytes());
    let mut out = [0u8; 8];
    hk.expand(&info, &mut out).expect("8 байт — допустимая длина");
    out
}

/// Метка на сейчас (для отправки).
pub(crate) fn tag_now(secret: &[u8; 32], device: &[u8; 32], now_unix: u64) -> Tag {
    tag(secret, device, epoch_of(now_unix, DEFAULT_EPOCH_SECS))
}

/// Метки, которые сейчас могут прийти: вчера, сегодня, завтра (часы расходятся).
pub(crate) fn tags_around(secret: &[u8; 32], device: &[u8; 32], now_unix: u64) -> [Tag; 3] {
    let e = epoch_of(now_unix, DEFAULT_EPOCH_SECS);
    [tag(secret, device, e.saturating_sub(1)), tag(secret, device, e), tag(secret, device, e + 1)]
}

/// Наибольшее тело события: NIP-44 дополняет до 40 960 байт, а следующий шаг
/// (49 152) после base64 уже не пролезает на релей в 64 КиБ.
pub const MAX_BODY: usize = 40_960;

/// Общее содержимое события на несколько устройств: дополняется (`SHARED_BUCKETS`)
/// и шифруется один раз случайным ключом. Каждому устройству уходит только ключ —
/// иначе пять полных копий длинного сообщения не уложились бы в одно событие.
pub fn seal_content(payload: &[u8]) -> Result<(Zeroizing<[u8; 32]>, Vec<u8>)> {
    let mut key = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(key.as_mut());
    let mut nonce = [0u8; 24];
    OsRng.fill_bytes(&mut nonce);
    let padded = Zeroizing::new(pad_in(payload, &SHARED_BUCKETS)?);
    let cipher = XChaCha20Poly1305::new(Key::from_slice(key.as_ref()));
    let sealed = cipher.encrypt(XNonce::from_slice(&nonce), padded.as_slice()).map_err(|_| CoreError::Encryption)?;
    let mut out = Vec::with_capacity(24 + sealed.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok((key, out))
}

/// Тело события для нескольких устройств: копии ключа по меткам и общее содержимое.
pub fn pack(sender: Tag, copies: &[(Tag, Vec<u8>)], content: &[u8]) -> Result<Vec<u8>> {
    if copies.is_empty() || copies.len() > MAX_DEVICES * 2 {
        return Err(CoreError::Encryption);
    }
    let size = 10 + copies.iter().map(|(_, b)| 10 + b.len()).sum::<usize>() + content.len();
    if size > MAX_BODY {
        return Err(CoreError::Encryption);
    }
    let mut out = Vec::with_capacity(size);
    out.push(MULTI);
    out.extend_from_slice(&sender);
    out.push(copies.len() as u8);
    for (t, body) in copies {
        let len = u16::try_from(body.len()).map_err(|_| CoreError::Encryption)?;
        out.extend_from_slice(t);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(body);
    }
    out.extend_from_slice(content);
    Ok(out)
}

/// Разобранное тело на несколько устройств: чья метка, копии ключа по меткам
/// и общее содержимое.
pub struct Multi<'a> {
    pub sender: Tag,
    pub copies: Vec<(Tag, &'a [u8])>,
    pub content: &'a [u8],
}

impl<'a> Multi<'a> {
    /// Открыть общее содержимое ключом из своей копии.
    pub fn open(&self, key: &[u8]) -> Option<Vec<u8>> {
        let key: &[u8; 32] = key.try_into().ok()?;
        let (nonce, sealed) = self.content.split_at_checked(24)?;
        let cipher = XChaCha20Poly1305::new(Key::from_slice(key));
        let padded = Zeroizing::new(cipher.decrypt(XNonce::from_slice(nonce), sealed).ok()?);
        unpad_in(&padded, &SHARED_BUCKETS).ok().map(<[u8]>::to_vec)
    }

    /// Копия для устройства с одной из меток `mine`.
    pub fn copy_for(&self, mine: &[Tag]) -> Option<&'a [u8]> {
        self.copies.iter().find(|(t, _)| mine.contains(t)).map(|(_, b)| *b)
    }
}

/// `None` — это старое тело Olm (или мусор).
pub fn unpack(body: &[u8]) -> Option<Multi<'_>> {
    let (&first, rest) = body.split_first()?;
    if first != MULTI || rest.len() < 9 {
        return None;
    }
    let sender: Tag = rest[..8].try_into().ok()?;
    let n = rest[8] as usize;
    if n == 0 || n > MAX_DEVICES * 2 {
        return None;
    }
    let mut pos = 9;
    let mut copies = Vec::with_capacity(n);
    for _ in 0..n {
        let t: Tag = rest.get(pos..pos + 8)?.try_into().ok()?;
        let len = u16::from_be_bytes(rest.get(pos + 8..pos + 10)?.try_into().ok()?) as usize;
        let b = rest.get(pos + 10..pos + 10 + len)?;
        copies.push((t, b));
        pos += 10 + len;
    }
    Some(Multi { sender, copies, content: rest.get(pos..)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_roundtrip_and_tags() {
        let secret = [5u8; 32];
        let (a, b) = ([1u8; 32], [2u8; 32]);
        let t = 1_800_000_000;
        assert_ne!(tag_now(&secret, &a, t), tag_now(&secret, &b, t));
        assert_ne!(tag_now(&secret, &a, t), tag_now(&secret, &a, t + DEFAULT_EPOCH_SECS), "метки меняются каждые сутки");
        assert_ne!(tag_now(&secret, &a, t), tag_now(&[6u8; 32], &a, t), "без секрета пары не связать");
        assert!(tags_around(&secret, &a, t + DEFAULT_EPOCH_SECS).contains(&tag_now(&secret, &a, t)));

        let (key, content) = seal_content(b"hello").unwrap();
        assert_eq!(content.len(), 24 + 1024 + 16, "содержимое дополнено до корзины");
        let body = pack(tag_now(&secret, &a, t), &[(tag_now(&secret, &b, t), vec![9; 300]), ([7; 8], vec![1, 2])], &content).unwrap();
        let m = unpack(&body).unwrap();
        assert_eq!(m.sender, tag_now(&secret, &a, t));
        assert_eq!(m.copy_for(&tags_around(&secret, &b, t)).unwrap(), &[9u8; 300][..]);
        assert_eq!(m.copy_for(&[[7; 8]]).unwrap(), &[1u8, 2][..]);
        assert!(m.copy_for(&[[8; 8]]).is_none());
        assert_eq!(m.open(key.as_ref()).unwrap(), b"hello");
        assert!(m.open(&[0u8; 32]).is_none(), "чужой ключ не открывает");
        // Старое тело Olm и обрезанное — не наше.
        assert!(unpack(&[0, 1, 2, 3]).is_none());
        assert!(unpack(&body[..body.len() - 1]).unwrap().open(key.as_ref()).is_none());

        // Самое длинное содержимое и пять копий ключа укладываются в одно событие.
        let (_, big) = seal_content(&vec![1u8; SHARED_BUCKETS[3] - 4]).unwrap();
        let five: Vec<(Tag, Vec<u8>)> = (0..5).map(|i| ([i; 8], vec![0u8; 1250])).collect();
        assert!(pack([0; 8], &five, &big).is_ok());
        assert!(seal_content(&vec![1u8; SHARED_BUCKETS[3]]).is_err());
    }
}
