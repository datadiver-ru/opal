//! Меняющиеся адреса получателя.
//!
//! На релее пакет помечается адресом получателя. Если бы это был постоянный
//! ключ пользователя, релей за неделю собрал бы, кто сколько и когда получает.
//! Поэтому адрес выводится из общего секрета пары и номера эпохи и меняется
//! каждую эпоху (по умолчанию — сутки). Без секрета адреса разных эпох
//! выглядят как случайные и не связываются между собой.
//!
//! У каждого направления свой адрес: «A → B» и «B → A» различаются,
//! иначе релей увидел бы, что два потока пакетов — это один диалог.

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Длительность эпохи по умолчанию — сутки.
pub const DEFAULT_EPOCH_SECS: u64 = 24 * 60 * 60;

/// Метка версии протокола: при смене схемы адреса меняются полностью.
const LABEL: &[u8] = b"opal/v1/addr";

/// Направление внутри пары. Стороны договариваются о ролях при приглашении:
/// пригласивший — `Inviter`, принявший — `Invitee`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Пакеты, которые получает пригласивший.
    ToInviter,
    /// Пакеты, которые получает принявший приглашение.
    ToInvitee,
}

impl Direction {
    fn tag(self) -> u8 {
        match self {
            Direction::ToInviter => 1,
            Direction::ToInvitee => 2,
        }
    }
}

/// Общий секрет пары контактов для вывода адресов. Стирается из памяти при удалении.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct AddressSecret([u8; 32]);

impl AddressSecret {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Сам секрет — только для сохранения в зашифрованное хранилище.
    pub(crate) fn expose(&self) -> &[u8; 32] {
        &self.0
    }

    /// Адрес (32 байта, на релее — hex-строка) для направления и эпохи.
    pub fn address(&self, direction: Direction, epoch: u64) -> [u8; 32] {
        let hk = Hkdf::<Sha256>::new(Some(LABEL), &self.0);
        let mut info = [0u8; 9];
        info[0] = direction.tag();
        info[1..].copy_from_slice(&epoch.to_be_bytes());
        let mut out = [0u8; 32];
        hk.expand(&info, &mut out).expect("32 байта — допустимая длина для HKDF-SHA256");
        out
    }

    /// Адреса, которые нужно слушать сейчас: текущая эпоха и соседние.
    /// Соседние нужны, потому что часы у собеседников и релеев расходятся,
    /// а пакет мог уйти прямо на границе эпох.
    pub fn listening_addresses(&self, direction: Direction, now_unix: u64, epoch_secs: u64) -> [[u8; 32]; 3] {
        let e = epoch_of(now_unix, epoch_secs);
        [
            self.address(direction, e.saturating_sub(1)),
            self.address(direction, e),
            self.address(direction, e + 1),
        ]
    }
}

/// Номер эпохи для момента времени.
pub fn epoch_of(unix_secs: u64, epoch_secs: u64) -> u64 {
    unix_secs / epoch_secs.max(1)
}

/// Адрес в виде hex-строки (так он попадает в тег события на релее).
pub fn to_hex(addr: &[u8; 32]) -> String {
    addr.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(byte: u8) -> AddressSecret {
        AddressSecret::from_bytes([byte; 32])
    }

    #[test]
    fn deterministic_for_both_sides() {
        let a = secret(7);
        let b = secret(7);
        assert_eq!(a.address(Direction::ToInvitee, 100), b.address(Direction::ToInvitee, 100));
    }

    #[test]
    fn changes_every_epoch() {
        let s = secret(7);
        assert_ne!(s.address(Direction::ToInvitee, 100), s.address(Direction::ToInvitee, 101));
    }

    #[test]
    fn directions_differ() {
        let s = secret(7);
        assert_ne!(s.address(Direction::ToInviter, 100), s.address(Direction::ToInvitee, 100));
    }

    #[test]
    fn different_pairs_differ() {
        assert_ne!(secret(1).address(Direction::ToInvitee, 5), secret(2).address(Direction::ToInvitee, 5));
    }

    #[test]
    fn listening_window_covers_neighbour_epochs() {
        let s = secret(9);
        let now = 10 * DEFAULT_EPOCH_SECS + 5;
        let win = s.listening_addresses(Direction::ToInviter, now, DEFAULT_EPOCH_SECS);
        assert_eq!(win[0], s.address(Direction::ToInviter, 9));
        assert_eq!(win[1], s.address(Direction::ToInviter, 10));
        assert_eq!(win[2], s.address(Direction::ToInviter, 11));
    }

    #[test]
    fn hex_is_64_chars() {
        assert_eq!(to_hex(&secret(3).address(Direction::ToInvitee, 1)).len(), 64);
    }
}
