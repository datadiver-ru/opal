//! Приглашение — единственный способ найти человека в Опале.
//!
//! Каталога пользователей нет. A показывает B приглашение (QR или ссылку),
//! B его принимает и отправляет первое зашифрованное сообщение.
//! Без приглашения ни адресов, ни ключей A узнать нельзя.
//!
//! Двоичный формат (все числа big-endian):
//! ```text
//! version: u8 (= 1)
//! identity_key: [u8; 32]   Curve25519 ключ личности A
//! one_time_key: [u8; 32]   одноразовый Curve25519 ключ A для этой пары
//! secret: [u8; 32]         секрет приглашения: из него выводятся адреса пары
//! expires_at: u64          unix-время, после которого приглашение не принимается
//! relays: u8 count, затем count × (u8 len, utf-8 строка)
//! checksum: [u8; 4]        первые 4 байта SHA-256 от всего предыдущего
//! ```
//! Текстовая форма: `opal1` + base64url без `=`; ссылка: `opal://invite#<текст>`.
//!
//! Важно: секрет приглашения — это секрет. Утёкшее приглашение не раскрывает
//! переписку (её защищает Olm), но позволяет следить за адресами пары и
//! вклиниться первым. Поэтому приглашения одноразовые и короткоживущие,
//! а после первого сообщения пара переходит на новый секрет (см. session.rs).

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use crate::error::{CoreError, Result};

pub const VERSION: u8 = 1;
pub const TEXT_PREFIX: &str = "opal1";
pub const LINK_PREFIX: &str = "opal://invite#";
/// Привязка устройства — отдельные префиксы, чтобы её нельзя было принять как контакт.
pub const DEVICE_TEXT_PREFIX: &str = "opald1";
pub const DEVICE_LINK_PREFIX: &str = "opal://link#";
pub const MAX_RELAYS: usize = 8;

#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    pub identity_key: [u8; 32],
    pub one_time_key: [u8; 32],
    pub secret: [u8; 32],
    pub expires_at: u64,
    pub relays: Vec<String>,
}

impl Drop for Invite {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

impl std::fmt::Debug for Invite {
    // Секрет в логи не попадает никогда.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Invite")
            .field("expires_at", &self.expires_at)
            .field("relays", &self.relays)
            .finish_non_exhaustive()
    }
}

fn validate_relay(url: &str) -> Result<()> {
    let ok_scheme = url.starts_with("wss://") || url.starts_with("ws://");
    // Нешифрованный ws:// допустим только для .onion: там шифрует сам Tor.
    let plain_ok = !url.starts_with("ws://") || url.split('/').nth(2).is_some_and(|h| h.split(':').next().unwrap_or("").ends_with(".onion"));
    if !ok_scheme || !plain_ok || url.len() > 255 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(CoreError::InviteRelay(url.to_string()));
    }
    Ok(())
}

impl Invite {
    pub fn is_expired(&self, now_unix: u64) -> bool {
        now_unix >= self.expires_at
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.relays.is_empty() || self.relays.len() > MAX_RELAYS {
            return Err(CoreError::InviteRelay(format!("нужно от 1 до {MAX_RELAYS} релеев")));
        }
        let mut out = Vec::with_capacity(160);
        out.push(VERSION);
        out.extend_from_slice(&self.identity_key);
        out.extend_from_slice(&self.one_time_key);
        out.extend_from_slice(&self.secret);
        out.extend_from_slice(&self.expires_at.to_be_bytes());
        out.push(self.relays.len() as u8);
        for r in &self.relays {
            validate_relay(r)?;
            out.push(r.len() as u8);
            out.extend_from_slice(r.as_bytes());
        }
        let sum = Sha256::digest(&out);
        out.extend_from_slice(&sum[..4]);
        Ok(out)
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        const FIXED: usize = 1 + 32 * 3 + 8 + 1;
        if data.len() < FIXED + 4 {
            return Err(CoreError::InviteMalformed);
        }
        let (body, sum) = data.split_at(data.len() - 4);
        if Sha256::digest(body)[..4] != *sum {
            return Err(CoreError::InviteMalformed);
        }
        if body[0] != VERSION {
            return Err(CoreError::InviteVersion(body[0]));
        }
        let take32 = |at: usize| -> [u8; 32] { body[at..at + 32].try_into().expect("32 байта") };
        let identity_key = take32(1);
        let one_time_key = take32(33);
        let secret = take32(65);
        let expires_at = u64::from_be_bytes(body[97..105].try_into().expect("8 байт"));
        let count = body[105] as usize;
        if count == 0 || count > MAX_RELAYS {
            return Err(CoreError::InviteMalformed);
        }
        let mut pos = FIXED;
        let mut relays = Vec::with_capacity(count);
        for _ in 0..count {
            let len = *body.get(pos).ok_or(CoreError::InviteMalformed)? as usize;
            pos += 1;
            let raw = body.get(pos..pos + len).ok_or(CoreError::InviteMalformed)?;
            let url = std::str::from_utf8(raw).map_err(|_| CoreError::InviteMalformed)?.to_string();
            validate_relay(&url)?;
            relays.push(url);
            pos += len;
        }
        if pos != body.len() {
            return Err(CoreError::InviteMalformed);
        }
        Ok(Self { identity_key, one_time_key, secret, expires_at, relays })
    }

    /// Текст для QR-кода и копирования.
    pub fn to_text(&self) -> Result<String> {
        Ok(format!("{TEXT_PREFIX}{}", URL_SAFE_NO_PAD.encode(self.to_bytes()?)))
    }

    /// Ссылка. Всё после `#` никогда не уходит на сервер, даже если ссылку откроют в браузере.
    pub fn to_link(&self) -> Result<String> {
        Ok(format!("{LINK_PREFIX}{}", self.to_text()?))
    }

    /// Принимает и текст, и ссылку; пробелы и переносы (из мессенджеров и почты) игнорирует.
    pub fn parse(input: &str) -> Result<Self> {
        Self::parse_with(input, LINK_PREFIX, TEXT_PREFIX)
    }

    /// Ссылка привязки нового устройства (показывает новое, принимает главное).
    pub fn to_device_link(&self) -> Result<String> {
        Ok(format!("{DEVICE_LINK_PREFIX}{DEVICE_TEXT_PREFIX}{}", URL_SAFE_NO_PAD.encode(self.to_bytes()?)))
    }

    pub fn parse_device_link(input: &str) -> Result<Self> {
        Self::parse_with(input, DEVICE_LINK_PREFIX, DEVICE_TEXT_PREFIX)
    }

    fn parse_with(input: &str, link: &str, text_prefix: &str) -> Result<Self> {
        let compact: String = input.chars().filter(|c| !c.is_whitespace()).collect();
        let text = compact.strip_prefix(link).unwrap_or(&compact);
        let b64 = text.strip_prefix(text_prefix).ok_or(CoreError::InviteMalformed)?;
        let bytes = URL_SAFE_NO_PAD.decode(b64).map_err(|_| CoreError::InviteMalformed)?;
        Self::from_bytes(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Invite {
        Invite {
            identity_key: [1; 32],
            one_time_key: [2; 32],
            secret: [3; 32],
            expires_at: 1_800_000_000,
            relays: vec!["wss://relay.example.org".into(), "ws://abcdefghij234567.onion".into()],
        }
    }

    #[test]
    fn text_roundtrip() {
        let inv = sample();
        let text = inv.to_text().unwrap();
        assert!(text.starts_with("opal1"));
        assert_eq!(Invite::parse(&text).unwrap(), inv);
    }

    #[test]
    fn link_roundtrip_with_whitespace() {
        let inv = sample();
        let link = inv.to_link().unwrap();
        let mangled = format!("  {}\n{} ", &link[..30], &link[30..]);
        assert_eq!(Invite::parse(&mangled).unwrap(), inv);
    }

    #[test]
    fn typo_is_detected() {
        let mut text = sample().to_text().unwrap().into_bytes();
        let i = text.len() / 2;
        text[i] = if text[i] == b'A' { b'B' } else { b'A' };
        assert!(matches!(Invite::parse(std::str::from_utf8(&text).unwrap()), Err(CoreError::InviteMalformed)));
    }

    #[test]
    fn plain_ws_only_for_onion() {
        let mut inv = sample();
        inv.relays = vec!["ws://relay.example.org".into()];
        assert!(matches!(inv.to_bytes(), Err(CoreError::InviteRelay(_))));
        inv.relays = vec!["https://relay.example.org".into()];
        assert!(matches!(inv.to_bytes(), Err(CoreError::InviteRelay(_))));
    }

    #[test]
    fn future_version_is_reported() {
        let mut bytes = sample().to_bytes().unwrap();
        bytes[0] = 9;
        let n = bytes.len() - 4;
        let sum = Sha256::digest(&bytes[..n]);
        bytes[n..].copy_from_slice(&sum[..4]);
        assert!(matches!(Invite::from_bytes(&bytes), Err(CoreError::InviteVersion(9))));
    }

    #[test]
    fn debug_hides_secret() {
        let s = format!("{:?}", sample());
        assert!(!s.contains("secret") && !s.contains("[3, 3"));
    }

    #[test]
    fn fits_in_a_qr_code() {
        // QR версии 10 (уровень коррекции M) вмещает ~213 байт двоичных данных
        // или ~395 буквенно-цифровых символов; текст по ссылке должен быть заметно короче 400.
        let text = sample().to_link().unwrap();
        assert!(text.len() < 400, "длина {}", text.len());
    }
}
