//! Группы: общий адрес на релеях и свой ключ отправителя у каждого участника.
//!
//! Сообщение в группу публикуется один раз — на адрес группы, который, как и у
//! пары, меняется каждые сутки (из секрета группы и номера эпохи). Внутри два слоя:
//!
//! 1. **Ключ отправителя** (Megolm из vodozemac): у каждого участника свой
//!    храповик. Сообщение подписано ключом его сессии — другой участник не может
//!    написать от чужого имени. Ключ сессии участники получают через создателя
//!    группы, по зашифрованным перепискам пар (engine).
//! 2. **Ключ группы** (XChaCha20-Poly1305 из секрета группы) поверх: релей не видит
//!    ни идентификатор сессии отправителя, ни номер сообщения — по ним он связал бы
//!    сообщения одного человека между сутками и посчитал, кто сколько пишет.
//!
//! Когда состав меняется, создатель раздаёт новый секрет: удалённый участник не
//! видит новый адрес и не снимает внешний слой, новый — не читает старую переписку.
//!
//! Формат тела события: `[версия = 1][nonce: 24][шифртекст]`, внутри —
//! `[идентификатор сессии: 32][сообщение Megolm]`, в нём — дополненные данные.

use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand_core::{OsRng, RngCore};
use sha2::Sha256;
use vodozemac::megolm::{GroupSession, GroupSessionPickle, InboundGroupSession, InboundGroupSessionPickle, MegolmMessage, SessionConfig, SessionKey};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::address::{epoch_of, DEFAULT_EPOCH_SECS};
use crate::error::{CoreError, Result};
use crate::padding::{pad, unpad};
use crate::session::Packet;

const ADDR_LABEL: &[u8] = b"opal/v1/group/addr";
const SEAL_LABEL: &[u8] = b"opal/v1/group/seal";
const SEAL_AAD: &[u8] = b"opal/v1/group";
const VERSION: u8 = 1;
const NONCE: usize = 24;

/// Секрет группы: из него — адреса по эпохам и внешний ключ. Стирается из памяти.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct GroupSecret([u8; 32]);

impl GroupSecret {
    pub fn generate() -> Self {
        let mut s = [0u8; 32];
        OsRng.fill_bytes(&mut s);
        Self(s)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Сам секрет — для хранилища и для передачи участникам по переписке пары.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Адрес группы в эпоху.
    pub fn address(&self, epoch: u64) -> [u8; 32] {
        let hk = Hkdf::<Sha256>::new(Some(ADDR_LABEL), &self.0);
        let mut out = [0u8; 32];
        hk.expand(&epoch.to_be_bytes(), &mut out).expect("32 байта — допустимая длина для HKDF-SHA256");
        out
    }

    /// Куда писать сейчас.
    pub fn sending_address(&self, now_unix: u64) -> [u8; 32] {
        self.address(epoch_of(now_unix, DEFAULT_EPOCH_SECS))
    }

    /// Что слушать: текущая эпоха и соседние (часы расходятся).
    pub fn listening_addresses(&self, now_unix: u64) -> [[u8; 32]; 3] {
        let e = epoch_of(now_unix, DEFAULT_EPOCH_SECS);
        [self.address(e.saturating_sub(1)), self.address(e), self.address(e + 1)]
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        let hk = Hkdf::<Sha256>::new(Some(SEAL_LABEL), &self.0);
        let mut key = Zeroizing::new([0u8; 32]);
        hk.expand(b"key", key.as_mut()).expect("32 байта — допустимая длина для HKDF-SHA256");
        XChaCha20Poly1305::new(key.as_ref().into())
    }
}

/// Своя исходящая сессия в группе (храповик отправителя).
pub struct GroupSender {
    session: GroupSession,
}

impl GroupSender {
    pub fn new() -> Self {
        Self { session: GroupSession::new(SessionConfig::version_1()) }
    }

    /// Идентификатор сессии (открытый ключ подписи).
    pub fn session_id(&self) -> [u8; 32] {
        decode_id(&self.session.session_id()).expect("vodozemac отдаёт 32 байта в base64")
    }

    /// Ключ для участников: с ним они расшифруют всё, что я напишу дальше.
    pub fn session_key(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(self.session.session_key().to_bytes())
    }

    /// Шифрует сообщение в группу: пакет на текущий адрес.
    pub fn encrypt(&mut self, secret: &GroupSecret, payload: &[u8], now_unix: u64) -> Result<Packet> {
        let mut padded = pad(payload)?;
        let message = self.session.encrypt(&padded).to_bytes();
        padded.zeroize();
        let mut inner = Zeroizing::new(Vec::with_capacity(32 + message.len()));
        inner.extend_from_slice(&self.session_id());
        inner.extend_from_slice(&message);
        let mut nonce = [0u8; NONCE];
        OsRng.fill_bytes(&mut nonce);
        let sealed = secret
            .cipher()
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: &inner, aad: SEAL_AAD })
            .map_err(|_| CoreError::Encryption)?;
        let mut body = Vec::with_capacity(1 + NONCE + sealed.len());
        body.push(VERSION);
        body.extend_from_slice(&nonce);
        body.extend_from_slice(&sealed);
        Ok(Packet { address: secret.sending_address(now_unix), body })
    }

    /// Сохранение (зашифровано `pickle_key`).
    pub fn export(&self, pickle_key: &[u8; 32]) -> String {
        self.session.pickle().encrypt(pickle_key)
    }

    pub fn import(data: &str, pickle_key: &[u8; 32]) -> Result<Self> {
        let pickle = GroupSessionPickle::from_encrypted(data, pickle_key).map_err(|_| CoreError::Storage)?;
        Ok(Self { session: GroupSession::from_pickle(pickle) })
    }
}

impl Default for GroupSender {
    fn default() -> Self {
        Self::new()
    }
}

/// Входящая сессия одного участника.
pub struct GroupReceiver {
    session: InboundGroupSession,
}

impl GroupReceiver {
    /// Из ключа, который участник разослал ([`GroupSender::session_key`]).
    pub fn from_key(key: &[u8]) -> Result<Self> {
        let key = SessionKey::from_bytes(key).map_err(|_| CoreError::PacketMalformed)?;
        Ok(Self { session: InboundGroupSession::new(&key, SessionConfig::version_1()) })
    }

    pub fn session_id(&self) -> [u8; 32] {
        decode_id(&self.session.session_id()).expect("vodozemac отдаёт 32 байта в base64")
    }

    /// Расшифровывает сообщение этого участника: данные и номер в его храповике
    /// (по паре «сессия, номер» движок отсеивает повторы).
    pub fn decrypt(&mut self, sealed: &Sealed) -> Result<(Vec<u8>, u32)> {
        if sealed.sender != self.session_id() {
            return Err(CoreError::Decryption);
        }
        let mut out = self.session.decrypt(&sealed.message).map_err(|_| CoreError::Decryption)?;
        let data = unpad(&out.plaintext).map(<[u8]>::to_vec);
        out.plaintext.zeroize();
        Ok((data?, out.message_index))
    }

    pub fn export(&self, pickle_key: &[u8; 32]) -> String {
        self.session.pickle().encrypt(pickle_key)
    }

    pub fn import(data: &str, pickle_key: &[u8; 32]) -> Result<Self> {
        let pickle = InboundGroupSessionPickle::from_encrypted(data, pickle_key).map_err(|_| CoreError::Storage)?;
        Ok(Self { session: InboundGroupSession::from_pickle(pickle) })
    }
}

/// Снятый внешний слой: чья сессия и само сообщение Megolm.
pub struct Sealed {
    pub sender: [u8; 32],
    message: MegolmMessage,
}

/// Снимает внешний слой ключом группы. Ошибка — чужое, старое или битое.
pub fn open(secret: &GroupSecret, body: &[u8]) -> Result<Sealed> {
    if body.len() < 1 + NONCE + 16 + 32 || body[0] != VERSION {
        return Err(CoreError::PacketMalformed);
    }
    let nonce = XNonce::from_slice(&body[1..1 + NONCE]);
    let inner = Zeroizing::new(
        secret
            .cipher()
            .decrypt(nonce, Payload { msg: &body[1 + NONCE..], aad: SEAL_AAD })
            .map_err(|_| CoreError::Decryption)?,
    );
    if inner.len() <= 32 {
        return Err(CoreError::PacketMalformed);
    }
    let sender: [u8; 32] = inner[..32].try_into().expect("32 байта");
    let message = MegolmMessage::from_bytes(&inner[32..]).map_err(|_| CoreError::PacketMalformed)?;
    Ok(Sealed { sender, message })
}

fn decode_id(b64: &str) -> Option<[u8; 32]> {
    let bytes = base64::engine::general_purpose::STANDARD_NO_PAD.decode(b64.trim_end_matches('=')).ok()?;
    bytes.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_800_000_000;

    #[test]
    fn members_read_each_other_and_outsiders_do_not() {
        let secret = GroupSecret::generate();
        let mut alice = GroupSender::new();
        let mut bob_reads_alice = GroupReceiver::from_key(&alice.session_key()).unwrap();
        assert_eq!(bob_reads_alice.session_id(), alice.session_id());

        let p = alice.encrypt(&secret, b"privet", T).unwrap();
        assert_eq!(p.address, secret.sending_address(T));
        assert!(secret.listening_addresses(T).contains(&p.address));
        let sealed = open(&secret, &p.body).unwrap();
        assert_eq!(sealed.sender, alice.session_id());
        let (data, index) = bob_reads_alice.decrypt(&sealed).unwrap();
        assert_eq!((data.as_slice(), index), (&b"privet"[..], 0));

        // Второе сообщение — следующий номер; тело дополнено до корзины.
        let p2 = alice.encrypt(&secret, b"eshche", T).unwrap();
        assert!(p2.body.len() > 1024);
        let (_, index) = bob_reads_alice.decrypt(&open(&secret, &p2.body).unwrap()).unwrap();
        assert_eq!(index, 1);

        // Без секрета группы внешний слой не снять; со старым секретом — тоже.
        assert!(open(&GroupSecret::generate(), &p.body).is_err());
        // Чужая сессия не читает: участник с другим ключом.
        let carol = GroupSender::new();
        let mut reads_carol = GroupReceiver::from_key(&carol.session_key()).unwrap();
        assert!(reads_carol.decrypt(&open(&secret, &p.body).unwrap()).is_err());
    }

    #[test]
    fn forged_or_tampered_messages_fail() {
        let secret = GroupSecret::generate();
        let mut alice = GroupSender::new();
        let mut reads_alice = GroupReceiver::from_key(&alice.session_key()).unwrap();
        let mut p = alice.encrypt(&secret, b"x", T).unwrap();
        let last = p.body.len() - 1;
        p.body[last] ^= 1;
        assert!(open(&secret, &p.body).is_err());

        // Мэллори знает секрет группы (она участник), но подделать Алису не может:
        // подставляет её идентификатор к своему сообщению.
        let mut mallory = GroupSender::new();
        let fake = mallory.encrypt(&secret, b"ya alisa", T).unwrap();
        let mut sealed = open(&secret, &fake.body).unwrap();
        sealed.sender = alice.session_id();
        assert!(reads_alice.decrypt(&sealed).is_err());
    }

    #[test]
    fn sessions_survive_export() {
        let key = [7u8; 32];
        let secret = GroupSecret::generate();
        let alice = GroupSender::new();
        let reads = GroupReceiver::from_key(&alice.session_key()).unwrap();
        let mut alice = GroupSender::import(&alice.export(&key), &key).unwrap();
        let mut reads = GroupReceiver::import(&reads.export(&key), &key).unwrap();
        let p = alice.encrypt(&secret, b"posle", T).unwrap();
        assert_eq!(reads.decrypt(&open(&secret, &p.body).unwrap()).unwrap().0, b"posle");
        assert!(GroupSender::import("musor", &key).is_err());
    }

    #[test]
    fn addresses_change_daily_and_differ_between_groups() {
        let a = GroupSecret::generate();
        let b = GroupSecret::generate();
        assert_ne!(a.address(1), a.address(2));
        assert_ne!(a.address(1), b.address(1));
        assert_eq!(a.address(5), GroupSecret::from_bytes(*a.as_bytes()).address(5));
    }
}
