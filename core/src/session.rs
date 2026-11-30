//! Разговор двух людей: Olm-сессия (double ratchet) плюс адреса на релеях.
//!
//! Пакет на релее: `[тип Olm-сообщения: u8][шифротекст]`, плюс адрес получателя.
//! Внутри шифротекста — открытый текст, дополненный до размера корзины
//! (padding.rs), поэтому длина пакетов не выдаёт длину сообщений.
//!
//! Открытый текст до дополнения — кадр:
//! ```text
//! 0x00 [данные]                         обычное сообщение
//! 0x01 [секрет пары: 32 байта][данные]  первое сообщение по приглашению
//! ```
//! В первом сообщении принявший приглашение передаёт новый секрет пары.
//! Все следующие пакеты обеих сторон ходят по адресам из него, а не из приглашения:
//! даже если приглашение утечёт, по нему видно только первое сообщение.

use vodozemac::olm::{OlmMessage, Session, SessionPickle};
use zeroize::{Zeroize, Zeroizing};

use crate::address::{epoch_of, AddressSecret, Direction, DEFAULT_EPOCH_SECS};
use crate::error::{CoreError, Result};
use crate::padding::{pad, unpad};

const FRAME_MESSAGE: u8 = 0x00;
const FRAME_HANDSHAKE: u8 = 0x01;

/// Версия формата сохранённого разговора.
const EXPORT_VERSION: u8 = 1;

/// Кто в паре приглашал. Определяет направление адресов.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Inviter,
    Invitee,
    /// Сессия между моими устройствами: все читают и пишут на один «свой» адрес.
    Own,
}

impl Role {
    fn outgoing(self) -> Direction {
        match self {
            Role::Inviter => Direction::ToInvitee,
            Role::Invitee | Role::Own => Direction::ToInviter,
        }
    }
    fn incoming(self) -> Direction {
        match self {
            Role::Inviter | Role::Own => Direction::ToInviter,
            Role::Invitee => Direction::ToInvitee,
        }
    }

    /// Другая сторона пары (у своих устройств — та же).
    pub fn other(self) -> Role {
        match self {
            Role::Inviter => Role::Invitee,
            Role::Invitee => Role::Inviter,
            Role::Own => Role::Own,
        }
    }

    pub fn to_byte(self) -> u8 {
        match self {
            Role::Inviter => 0,
            Role::Invitee => 1,
            Role::Own => 2,
        }
    }

    pub fn from_byte(b: u8) -> Option<Role> {
        match b {
            0 => Some(Role::Inviter),
            1 => Some(Role::Invitee),
            2 => Some(Role::Own),
            _ => None,
        }
    }
}

/// Пакет для релея: куда (адрес) и что (непрозрачные байты).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub address: [u8; 32],
    pub body: Vec<u8>,
}

pub struct Conversation {
    session: Session,
    role: Role,
    peer_identity: [u8; 32],
    addresses: AddressSecret,
}

/// Входящие адреса пары по секрету и роли — пока сессии ещё нет (новое устройство
/// ждёт первого сообщения) или для прежнего секрета после переезда пары.
pub fn listening_for(secret: &[u8; 32], role: Role, now_unix: u64) -> [[u8; 32]; 3] {
    AddressSecret::from_bytes(*secret).listening_addresses(role.incoming(), now_unix, DEFAULT_EPOCH_SECS)
}

/// Метки устройства по секрету пары (до появления сессии).
pub fn tags_for(secret: &[u8; 32], device: &[u8; 32], now_unix: u64) -> [crate::device::Tag; 3] {
    crate::device::tags_around(secret, device, now_unix)
}

/// Адрес отправки по секрету и роли.
pub fn sending_for(secret: &[u8; 32], role: Role, now_unix: u64) -> [u8; 32] {
    AddressSecret::from_bytes(*secret).address(role.outgoing(), epoch_of(now_unix, DEFAULT_EPOCH_SECS))
}

pub(crate) fn decode_body(body: &[u8]) -> Result<OlmMessage> {
    let (&kind, ciphertext) = body.split_first().ok_or(CoreError::PacketMalformed)?;
    OlmMessage::from_parts(kind as usize, ciphertext).map_err(|_| CoreError::PacketMalformed)
}

fn encode_body(message: &OlmMessage) -> Vec<u8> {
    let (kind, ciphertext) = message.to_parts();
    let mut body = Vec::with_capacity(1 + ciphertext.len());
    body.push(kind as u8);
    body.extend_from_slice(&ciphertext);
    body
}

impl Conversation {
    pub(crate) fn new(session: Session, role: Role, peer_identity: [u8; 32], addresses: AddressSecret) -> Self {
        Self { session, role, peer_identity, addresses }
    }

    /// Сторона A: разбирает первое сообщение и забирает из него секрет пары.
    pub(crate) fn from_handshake(session: Session, peer_identity: [u8; 32], padded: &[u8]) -> Result<(Self, Vec<u8>)> {
        let frame = unpad(padded)?;
        match frame.split_first() {
            Some((&FRAME_HANDSHAKE, rest)) if rest.len() >= 32 => {
                let mut secret: [u8; 32] = rest[..32].try_into().expect("32 байта");
                let conv = Self::new(session, Role::Inviter, peer_identity, AddressSecret::from_bytes(secret));
                secret.zeroize();
                Ok((conv, rest[32..].to_vec()))
            }
            _ => Err(CoreError::NotAnInviteReply),
        }
    }

    /// Новая сессия от устройства собеседника (или моего): первое сообщение — обычное.
    pub(crate) fn from_first_message(
        session: Session,
        role: Role,
        peer_identity: [u8; 32],
        secret: [u8; 32],
        padded: &[u8],
    ) -> Result<(Self, Vec<u8>)> {
        let frame = unpad(padded)?;
        match frame.split_first() {
            Some((&FRAME_MESSAGE, data)) => Ok((Self::new(session, role, peer_identity, AddressSecret::from_bytes(secret)), data.to_vec())),
            _ => Err(CoreError::PacketMalformed),
        }
    }

    /// Сохранение разговора: `[версия][роль][ключ собеседника: 32][секрет адресов: 32][Olm]`.
    ///
    /// Olm-сессия дополнительно зашифрована `pickle_key`, но секрет адресов лежит
    /// открыто — результат можно класть только в зашифрованное хранилище.
    /// Сессия меняется при каждом `encrypt`/`decrypt`: сохранять после каждого.
    pub fn export(&self, pickle_key: &[u8; 32]) -> Zeroizing<Vec<u8>> {
        let pickle = self.session.pickle().encrypt(pickle_key);
        let mut out = Zeroizing::new(Vec::with_capacity(66 + pickle.len()));
        out.push(EXPORT_VERSION);
        out.push(self.role.to_byte());
        out.extend_from_slice(&self.peer_identity);
        out.extend_from_slice(self.addresses.expose());
        out.extend_from_slice(pickle.as_bytes());
        out
    }

    /// Обратное к [`Conversation::export`].
    pub fn import(data: &[u8], pickle_key: &[u8; 32]) -> Result<Self> {
        if data.len() < 66 || data[0] != EXPORT_VERSION {
            return Err(CoreError::Storage);
        }
        let role = Role::from_byte(data[1]).ok_or(CoreError::Storage)?;
        let peer_identity: [u8; 32] = data[2..34].try_into().expect("32 байта");
        let mut secret: [u8; 32] = data[34..66].try_into().expect("32 байта");
        let addresses = AddressSecret::from_bytes(secret);
        secret.zeroize();
        let pickle = std::str::from_utf8(&data[66..]).map_err(|_| CoreError::Storage)?;
        let session = SessionPickle::from_encrypted(pickle, pickle_key).map_err(|_| CoreError::Storage)?;
        Ok(Self::new(Session::from_pickle(session), role, peer_identity, addresses))
    }

    pub fn role(&self) -> Role {
        self.role
    }

    /// Секрет адресов пары — чтобы передать его своему новому устройству
    /// (только по сессии между моими устройствами).
    pub fn address_secret(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(*self.addresses.expose())
    }

    /// Сменить секрет адресов и роль: сессия остаётся, адреса — новые.
    /// Так пара переезжает после отвязки устройства, а привязка — на «свой» адрес.
    pub fn set_addresses(&mut self, secret: [u8; 32], role: Role) {
        self.addresses = AddressSecret::from_bytes(secret);
        self.role = role;
    }

    /// Метка устройства `device` в этой паре сейчас (для тела на несколько устройств).
    pub fn tag(&self, device: &[u8; 32], now_unix: u64) -> crate::device::Tag {
        crate::device::tag_now(self.addresses.expose(), device, now_unix)
    }

    /// Метки `device`, которые могут прийти сейчас (вчера, сегодня, завтра).
    pub fn tags(&self, device: &[u8; 32], now_unix: u64) -> [crate::device::Tag; 3] {
        crate::device::tags_around(self.addresses.expose(), device, now_unix)
    }

    /// Ключ личности собеседника — для сверки кодов безопасности при встрече.
    pub fn peer_identity(&self) -> [u8; 32] {
        self.peer_identity
    }

    /// Адреса, которые нужно слушать на релеях для входящих сообщений.
    pub fn listening_addresses(&self, now_unix: u64) -> [[u8; 32]; 3] {
        self.addresses.listening_addresses(self.role.incoming(), now_unix, DEFAULT_EPOCH_SECS)
    }

    /// Адреса моего направления: мои другие устройства берут оттуда части моих файлов.
    pub fn sending_addresses(&self, now_unix: u64) -> [[u8; 32]; 3] {
        self.addresses.listening_addresses(self.role.outgoing(), now_unix, DEFAULT_EPOCH_SECS)
    }

    fn seal(&mut self, frame: &[u8]) -> Result<Vec<u8>> {
        let mut padded = pad(frame)?;
        let result = self.session.encrypt(&padded).map_err(|_| CoreError::Encryption);
        padded.zeroize();
        Ok(encode_body(&result?))
    }

    pub(crate) fn encrypt_handshake(&mut self, address: [u8; 32], pair_secret: &[u8; 32], payload: &[u8]) -> Result<Packet> {
        let mut frame = Vec::with_capacity(33 + payload.len());
        frame.push(FRAME_HANDSHAKE);
        frame.extend_from_slice(pair_secret);
        frame.extend_from_slice(payload);
        let body = self.seal(&frame);
        frame.zeroize();
        Ok(Packet { address, body: body? })
    }

    /// Адрес, на который сейчас уходят пакеты собеседнику (например, для повторной
    /// отправки части файла — она шифруется не Olm, а ключом файла).
    pub fn sending_address(&self, now_unix: u64) -> [u8; 32] {
        self.addresses.address(self.role.outgoing(), epoch_of(now_unix, DEFAULT_EPOCH_SECS))
    }

    /// Только тело Olm, без адреса: копия для одного устройства в общем событии.
    pub fn encrypt_body(&mut self, payload: &[u8]) -> Result<Vec<u8>> {
        let mut frame = Vec::with_capacity(1 + payload.len());
        frame.push(FRAME_MESSAGE);
        frame.extend_from_slice(payload);
        let body = self.seal(&frame);
        frame.zeroize();
        body
    }

    /// Шифрует сообщение собеседнику.
    pub fn encrypt(&mut self, payload: &[u8], now_unix: u64) -> Result<Packet> {
        let mut frame = Vec::with_capacity(1 + payload.len());
        frame.push(FRAME_MESSAGE);
        frame.extend_from_slice(payload);
        let body = self.seal(&frame);
        frame.zeroize();
        let address = self.addresses.address(self.role.outgoing(), epoch_of(now_unix, DEFAULT_EPOCH_SECS));
        Ok(Packet { address, body: body? })
    }

    /// Расшифровывает входящий пакет.
    pub fn decrypt(&mut self, body: &[u8]) -> Result<Vec<u8>> {
        let message = decode_body(body)?;
        let mut padded = self.session.decrypt(&message).map_err(|_| CoreError::Decryption)?;
        let result = match unpad(&padded)?.split_first() {
            Some((&FRAME_MESSAGE, data)) => Ok(data.to_vec()),
            // Повтор первого сообщения после установки сессии (например, релей прислал дубль).
            Some((&FRAME_HANDSHAKE, rest)) if rest.len() >= 32 => Ok(rest[32..].to_vec()),
            _ => Err(CoreError::PacketMalformed),
        };
        padded.zeroize();
        result
    }
}
