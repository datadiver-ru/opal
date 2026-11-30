//! Ядро мессенджера Опал.
//!
//! Модули по этапу 1 дорожной карты (docs/ARCHITECTURE.md, раздел 12):
//! - [`padding`] — дополнение пакетов до фиксированных размеров;
//! - [`address`] — меняющиеся адреса получателя для Nostr-релеев;
//! - [`invite`] — приглашение (QR/ссылка), единственный способ найти человека;
//! - [`identity`] — ключи на устройстве, создание и приём приглашений;
//! - [`session`] — разговор: Olm (double ratchet) + адреса + дополнение;
//! - [`group`] — группы: общий адрес, ключи отправителей (Megolm) и ключ группы;
//! - [`device`] — несколько устройств: тело события с копиями для каждого.
//!
//! Транспорт (Nostr, Tor) — в `opal-transport`, хранилище — в `opal-store`.

pub mod address;
pub mod device;
pub mod error;
pub mod group;
pub mod identity;
pub mod invite;
pub mod padding;
pub mod session;

pub use error::{CoreError, Result};
pub use identity::{Identity, PendingInvite};
pub use invite::Invite;
pub use session::{Conversation, Packet, Role};
