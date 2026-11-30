//! Конверт: пакет Опала ↔ событие Nostr.
//!
//! Пакет уходит на релей как обычная «подарочная обёртка» NIP-59 (kind 1059) —
//! такими же событиями тысячи людей отправляют личные сообщения в Nostr:
//!
//! - подпись — **одноразовым** ключом, новым для каждого пакета: отправитель не виден;
//! - тег `p` — публичный ключ, выведенный из адреса получателя (address.rs в ядре);
//!   для релея это обычный получатель, адреса разных суток между собой не связаны;
//! - содержимое — NIP-44 (одноразовый ключ → ключ адреса), внутри — Olm-пакет ядра;
//! - `expiration` (NIP-40): релей сам удаляет пакет через заданный срок;
//! - `created_at` сдвигается в прошлое на случайные 0–10 минут, чтобы точное время
//!   отправки не совпадало с моментом подключения.
//!
//! Снаружи пакет Опала неотличим от обычного личного сообщения Nostr.

use nostr::nips::nip44::{self, Version};
use nostr::prelude::*;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

use crate::error::{Result, TransportError};

/// Срок хранения пакета на релее по умолчанию — 14 дней.
pub const DEFAULT_TTL_SECS: u64 = 14 * 24 * 60 * 60;
/// Насколько в прошлое может быть сдвинуто `created_at`.
pub const MAX_BACKDATE_SECS: u64 = 10 * 60;

/// Ключи Nostr для адреса. Секрет выводится из адреса, поэтому его знают только
/// стороны пары (и только на нужные сутки). Публичная часть — тег `p` на релее.
pub fn address_keys(address: &[u8; 32]) -> Keys {
    let mut counter: u8 = 0;
    loop {
        let mut h = Sha256::new();
        h.update(b"opal/v1/nostr-address");
        h.update(address);
        h.update([counter]);
        // Вероятность, что хэш не годится в ключ secp256k1, — порядка 2^-128;
        // цикл здесь ради строгой корректности, а не на практике.
        if let Ok(sk) = SecretKey::from_slice(&h.finalize()) {
            return Keys::new(sk);
        }
        counter = counter.wrapping_add(1);
    }
}

/// Публичный ключ адреса — то, что увидит релей в теге `p`.
pub fn address_pubkey(address: &[u8; 32]) -> PublicKey {
    address_keys(address).public_key()
}

/// Упаковывает пакет ядра в событие Nostr.
pub fn wrap(packet: &opal_core::Packet, now_unix: u64, ttl_secs: u64) -> Result<Event> {
    let one_time = Keys::generate();
    let receiver = address_pubkey(&packet.address);
    let content = nip44::encrypt(one_time.secret_key(), &receiver, &packet.body, Version::V2)
        .map_err(|_| TransportError::Envelope("не удалось зашифровать конверт"))?;

    let backdate = OsRng.next_u64() % (MAX_BACKDATE_SECS + 1);
    let sent = now_unix.saturating_sub(backdate);
    let created_at = Timestamp::from_secs(sent);
    // Срок считаем от сдвинутого времени, а не от настоящего: иначе тег срока
    // выдал бы точный момент отправки. Запас на сдвиг — чтобы жить не меньше `ttl`.
    let expires = Timestamp::from_secs(sent.saturating_add(ttl_secs).saturating_add(MAX_BACKDATE_SECS));

    EventBuilder::new(Kind::GiftWrap, content)
        .tags([Tag::public_key(receiver), Tag::expiration(expires)])
        .custom_created_at(created_at)
        .finalize(&one_time)
        .map_err(|_| TransportError::Envelope("не удалось подписать конверт"))
}

/// Достаёт пакет ядра из события, пришедшего на адрес `address`.
/// Проверяет подпись, тип события и что оно действительно адресовано сюда.
pub fn unwrap(event: &Event, address: &[u8; 32]) -> Result<Vec<u8>> {
    if event.kind != Kind::GiftWrap {
        return Err(TransportError::Envelope("не тот тип события"));
    }
    event.verify().map_err(|_| TransportError::Envelope("неверная подпись события"))?;
    let keys = address_keys(address);
    if !event.tags.public_keys().any(|pk| pk == keys.public_key()) {
        return Err(TransportError::Envelope("событие адресовано не сюда"));
    }
    nip44::decrypt_to_bytes(keys.secret_key(), &event.pubkey, event.content.as_bytes())
        .map_err(|_| TransportError::Envelope("не удалось расшифровать конверт"))
}

/// Фильтр подписки на релее: наши адреса, события не старше `since`.
/// Запас на сдвиг `created_at` добавляется автоматически.
pub fn filter_for(addresses: &[[u8; 32]], since_unix: u64) -> Filter {
    Filter::new()
        .kind(Kind::GiftWrap)
        .pubkeys(addresses.iter().map(address_pubkey))
        .since(Timestamp::from_secs(since_unix.saturating_sub(MAX_BACKDATE_SECS)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn packet(addr: u8, body: &[u8]) -> opal_core::Packet {
        opal_core::Packet { address: [addr; 32], body: body.to_vec() }
    }

    #[test]
    fn roundtrip() {
        let p = packet(7, b"olm-bytes-here");
        let ev = wrap(&p, NOW, DEFAULT_TTL_SECS).unwrap();
        assert_eq!(ev.kind, Kind::GiftWrap);
        assert_eq!(unwrap(&ev, &p.address).unwrap(), p.body);
    }

    #[test]
    fn each_packet_has_a_fresh_signer() {
        let p = packet(7, b"x");
        let a = wrap(&p, NOW, DEFAULT_TTL_SECS).unwrap();
        let b = wrap(&p, NOW, DEFAULT_TTL_SECS).unwrap();
        assert_ne!(a.pubkey, b.pubkey, "отправителя нельзя связать между пакетами");
        assert_ne!(a.content, b.content);
    }

    #[test]
    fn looks_like_ordinary_gift_wrap() {
        let ev = wrap(&packet(1, b"x"), NOW, 3600).unwrap();
        assert_eq!(ev.tags.len(), 2);
        let ts = ev.created_at.as_secs();
        assert!((NOW - MAX_BACKDATE_SECS..=NOW).contains(&ts));
        // Срок не выдаёт настоящего времени отправки: он целиком выводится из
        // сдвинутого created_at, и событие живёт не меньше заказанного.
        let expires = ev.tags.expiration().unwrap().as_secs();
        assert_eq!(expires, ts + 3600 + MAX_BACKDATE_SECS);
        assert!(expires >= NOW + 3600);
        // В событии нет ничего от адреса, кроме выведенного из него публичного ключа.
        assert!(!ev.as_json().contains(&"07".repeat(32)));
    }

    #[test]
    fn wrong_address_is_rejected() {
        let ev = wrap(&packet(1, b"x"), NOW, 3600).unwrap();
        assert!(unwrap(&ev, &[2; 32]).is_err());
    }

    #[test]
    fn tampered_event_is_rejected() {
        let ev = wrap(&packet(1, b"x"), NOW, 3600).unwrap();
        let mut json: serde_json::Value = serde_json::from_str(&ev.as_json()).unwrap();
        json["content"] = serde_json::Value::String("AAAA".into());
        let forged = Event::from_json(json.to_string()).unwrap();
        assert!(unwrap(&forged, &[1; 32]).is_err());
    }

    #[test]
    fn largest_bucket_fits_relay_limits() {
        // Самая большая корзина ядра + накладные Olm (или заголовок части файла и
        // тег шифра) должны влезать в NIP-44, а событие целиком — в 64 КиБ:
        // столько по умолчанию принимает strfry, на котором многие релеи.
        let top = opal_core::padding::BUCKETS[opal_core::padding::BUCKETS.len() - 1];
        let ev = wrap(&packet(1, &vec![0u8; top + 200]), NOW, 3600).unwrap();
        let json = ev.as_json().len();
        assert!(json < 60 * 1024, "событие {json} байт — релеи его не примут");
    }

    #[test]
    fn filter_targets_address_keys() {
        let f = filter_for(&[[1; 32], [2; 32]], NOW);
        let json = f.as_json();
        assert!(json.contains(&address_pubkey(&[1; 32]).to_hex()));
        assert!(json.contains(&address_pubkey(&[2; 32]).to_hex()));
        assert!(json.contains("1059"));
    }
}
