//! Ключи хранилища.
//!
//! ```text
//! ключ устройства (Keystore / DPAPI, даёт приложение) ─┐
//! PIN → Argon2id(соль файла) ──────────────(если есть)─┴→ HKDF → KEK
//! KEK расшифровывает мастер-ключ (32 случайных байта, создаётся один раз)
//! мастер-ключ → HKDF → ключ записей, ключ меток, ключ Olm-сессий
//! ```
//!
//! Мастер-ключ хранится в файле только зашифрованным под KEK, поэтому смена PIN —
//! это перешифровка 32 байт, а не всей базы. Без ключа устройства файл бесполезен
//! даже при известном PIN, без PIN — бесполезен даже на самом устройстве.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::error::{Result, StoreError};

const NONCE: usize = 24;

/// Параметры Argon2id. Хранятся в файле открыто: без них не открыть, секрета в них нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    /// Память, КиБ.
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl KdfParams {
    /// По умолчанию: 64 МиБ, 3 прохода — около полсекунды на телефоне.
    /// Перебор 6-значного PIN на видеокартах при таких параметрах — годы, а не минуты.
    pub const DEFAULT: Self = Self { memory_kib: 64 * 1024, iterations: 3, parallelism: 1 };

    /// Только для тестов: быстро и небезопасно.
    #[doc(hidden)]
    pub const INSECURE_FAST: Self = Self { memory_kib: 64, iterations: 1, parallelism: 1 };

    pub(crate) fn to_bytes(self) -> [u8; 12] {
        let mut out = [0u8; 12];
        out[..4].copy_from_slice(&self.memory_kib.to_be_bytes());
        out[4..8].copy_from_slice(&self.iterations.to_be_bytes());
        out[8..].copy_from_slice(&self.parallelism.to_be_bytes());
        out
    }

    pub(crate) fn from_bytes(b: &[u8]) -> Result<Self> {
        if b.len() != 12 {
            return Err(StoreError::Corrupt);
        }
        let n = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().expect("4 байта"));
        Ok(Self { memory_kib: n(0), iterations: n(4), parallelism: n(8) })
    }
}

/// Ключ шифрования ключа (KEK) из ключа устройства и, если задан, PIN.
pub(crate) fn kek(device_key: &[u8; 32], pin: Option<&str>, salt: &[u8; 16], params: KdfParams) -> Result<Zeroizing<[u8; 32]>> {
    let mut ikm = Zeroizing::new(Vec::with_capacity(64));
    ikm.extend_from_slice(device_key);
    if let Some(pin) = pin {
        let p = Params::new(params.memory_kib, params.iterations, params.parallelism, Some(32)).map_err(|_| StoreError::Corrupt)?;
        let mut stretched = Zeroizing::new([0u8; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, p)
            .hash_password_into(pin.as_bytes(), salt, stretched.as_mut())
            .map_err(|_| StoreError::Corrupt)?;
        ikm.extend_from_slice(stretched.as_ref());
    }
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(salt), &ikm)
        .expand(b"opal/v1/store/kek", out.as_mut())
        .expect("32 байта — допустимая длина");
    Ok(out)
}

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    OsRng.fill_bytes(&mut b);
    b
}

/// Шифрование: `nonce(24) || шифротекст`. `aad` привязывает запись к её месту:
/// подменить одну строку базы другой не выйдет.
pub(crate) fn seal(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let nonce: [u8; NONCE] = random();
    let ct = XChaCha20Poly1305::new(key.into())
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plaintext, aad })
        .expect("XChaCha20-Poly1305 не отказывает на данных такого размера");
    let mut out = Vec::with_capacity(NONCE + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

pub(crate) fn open(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if sealed.len() < NONCE + 16 {
        return Err(StoreError::Corrupt);
    }
    let (nonce, ct) = sealed.split_at(NONCE);
    XChaCha20Poly1305::new(key.into())
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad })
        .map(Zeroizing::new)
        .map_err(|_| StoreError::Corrupt)
}

/// Рабочие ключи, выведенные из мастер-ключа. Стираются из памяти при закрытии хранилища.
#[derive(Zeroize, ZeroizeOnDrop)]
pub(crate) struct Keys {
    /// Шифрование записей.
    pub records: [u8; 32],
    /// Метки (HMAC) вместо открытых идентификаторов: какая переписка, какое событие.
    pub tags: [u8; 32],
    /// Дополнительное шифрование Olm-сессий и аккаунта (vodozemac pickle).
    pub pickle: [u8; 32],
}

impl Keys {
    pub fn derive(master: &[u8; 32]) -> Self {
        let hk = Hkdf::<Sha256>::new(Some(b"opal/v1/store"), master);
        let mut k = Self { records: [0; 32], tags: [0; 32], pickle: [0; 32] };
        hk.expand(b"records", &mut k.records).expect("32 байта");
        hk.expand(b"tags", &mut k.tags).expect("32 байта");
        hk.expand(b"pickle", &mut k.pickle).expect("32 байта");
        k
    }

    /// Метка: 16 байт HMAC-SHA256. По ней можно искать, но нельзя узнать исходное значение.
    pub fn tag(&self, domain: &[u8], value: &[u8]) -> [u8; 16] {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.tags).expect("HMAC принимает любой ключ");
        mac.update(domain);
        mac.update(&[0]);
        mac.update(value);
        mac.finalize().into_bytes()[..16].try_into().expect("16 байт")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_roundtrip_and_aad_binding() {
        let key = [5u8; 32];
        let s = seal(&key, b"place-1", b"secret");
        assert_eq!(open(&key, b"place-1", &s).unwrap().as_slice(), b"secret");
        assert!(open(&key, b"place-2", &s).is_err(), "запись нельзя переставить на другое место");
        assert!(open(&[6u8; 32], b"place-1", &s).is_err());
        assert_ne!(seal(&key, b"p", b"same"), seal(&key, b"p", b"same"), "nonce случайный");
    }

    #[test]
    fn pin_changes_kek() {
        let dev = [1u8; 32];
        let salt = [2u8; 16];
        let p = KdfParams::INSECURE_FAST;
        let none = kek(&dev, None, &salt, p).unwrap();
        let a = kek(&dev, Some("1234"), &salt, p).unwrap();
        let b = kek(&dev, Some("1235"), &salt, p).unwrap();
        assert_ne!(*none, *a);
        assert_ne!(*a, *b);
        assert_eq!(*a, *kek(&dev, Some("1234"), &salt, p).unwrap());
        assert_ne!(*a, *kek(&[9u8; 32], Some("1234"), &salt, p).unwrap(), "без ключа устройства PIN бесполезен");
    }
}
