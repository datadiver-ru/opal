//! Личность пользователя: ключи на устройстве и всё, что с ними делается.
//!
//! Личность — это Olm-аккаунт (vodozemac): долгоживущий Curve25519 ключ для
//! установки сессий и Ed25519 ключ для подписей. Никуда не публикуется:
//! ключ личности попадает только в приглашения, которые пользователь сам показал.

use hkdf::Hkdf;
use rand_core::{OsRng, RngCore};
use sha2::Sha256;
use vodozemac::olm::{Account, AccountPickle, OlmMessage, SessionConfig};
use vodozemac::Curve25519PublicKey;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::address::{epoch_of, AddressSecret, Direction, DEFAULT_EPOCH_SECS};
use crate::error::{CoreError, Result};
use crate::invite::Invite;
use crate::session::{Conversation, Packet, Role};

/// Конфигурация Olm: стабильная первая версия — именно она прошла аудит и работает в Matrix.
/// Вторая (полный MAC вместо усечённого до 8 байт) в vodozemac пока экспериментальная;
/// перейти на неё — отдельное решение с новой версией протокола Опала.
pub(crate) const OLM_CONFIG: SessionConfig = SessionConfig::version_1();

/// Срок жизни приглашения по умолчанию — сутки.
pub const DEFAULT_INVITE_TTL_SECS: u64 = 24 * 60 * 60;

pub struct Identity {
    account: Account,
}

/// Ожидающее приглашение на стороне A: что слушать и до какого времени.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct PendingInvite {
    secret: [u8; 32],
    pub expires_at: u64,
}

impl PendingInvite {
    /// Адреса, на которые придёт первое сообщение от принявшего приглашение.
    pub fn listening_addresses(&self, now_unix: u64) -> [[u8; 32]; 3] {
        invite_addresses(&self.secret).listening_addresses(Direction::ToInviter, now_unix, DEFAULT_EPOCH_SECS)
    }

    pub fn is_expired(&self, now_unix: u64) -> bool {
        now_unix >= self.expires_at
    }

    /// Сохранение: `[версия = 1][секрет: 32][срок: u64]`. Секрет — открыто,
    /// поэтому только в зашифрованное хранилище.
    pub fn export(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(41));
        out.push(1);
        out.extend_from_slice(&self.secret);
        out.extend_from_slice(&self.expires_at.to_be_bytes());
        out
    }

    pub fn import(data: &[u8]) -> Result<Self> {
        if data.len() != 41 || data[0] != 1 {
            return Err(CoreError::Storage);
        }
        let secret: [u8; 32] = data[1..33].try_into().expect("32 байта");
        let expires_at = u64::from_be_bytes(data[33..41].try_into().expect("8 байт"));
        Ok(Self { secret, expires_at })
    }
}

/// Адресный секрет для первого сообщения выводится из секрета приглашения,
/// с отдельной меткой, чтобы сам секрет приглашения нигде не использовался напрямую.
pub(crate) fn invite_addresses(invite_secret: &[u8; 32]) -> AddressSecret {
    let hk = Hkdf::<Sha256>::new(Some(b"opal/v1/invite"), invite_secret);
    let mut out = [0u8; 32];
    hk.expand(b"addresses", &mut out).expect("32 байта — допустимая длина");
    let s = AddressSecret::from_bytes(out);
    out.zeroize();
    s
}

impl Identity {
    /// Новая личность. Вызывается один раз при первом запуске.
    pub fn generate() -> Self {
        Self { account: Account::new() }
    }

    /// Публичный Curve25519 ключ личности (для сверки «кодов безопасности»).
    pub fn identity_key(&self) -> [u8; 32] {
        self.account.curve25519_key().to_bytes()
    }

    /// Публичный Ed25519 ключ для подписей.
    pub fn signing_key(&self) -> [u8; 32] {
        *self.account.ed25519_key().as_bytes()
    }

    /// Сохранение: аккаунт шифруется ключом хранилища (тот, что лежит в Keychain/Keystore/DPAPI).
    pub fn to_encrypted(&self, storage_key: &[u8; 32]) -> String {
        self.account.pickle().encrypt(storage_key)
    }

    pub fn from_encrypted(data: &str, storage_key: &[u8; 32]) -> Result<Self> {
        let pickle = AccountPickle::from_encrypted(data, storage_key).map_err(|_| CoreError::Storage)?;
        Ok(Self { account: Account::from_pickle(pickle) })
    }

    /// A создаёт приглашение. Приглашение показывается B, `PendingInvite` остаётся у A.
    pub fn create_invite(&mut self, relays: Vec<String>, now_unix: u64, ttl_secs: u64) -> Result<(Invite, PendingInvite)> {
        let one_time_key = *self
            .account
            .generate_one_time_keys(1)
            .created
            .first()
            .ok_or(CoreError::SessionCreation)?;
        self.account.mark_keys_as_published();

        let mut secret = [0u8; 32];
        OsRng.fill_bytes(&mut secret);
        let expires_at = now_unix.saturating_add(ttl_secs);
        let invite = Invite {
            identity_key: self.identity_key(),
            one_time_key: one_time_key.to_bytes(),
            secret,
            expires_at,
            relays,
        };
        invite.to_bytes()?; // проверка релеев сразу, а не при показе QR
        let pending = PendingInvite { secret, expires_at };
        secret.zeroize();
        Ok((invite, pending))
    }

    /// Новое устройство показывает ссылку привязки — это приглашение на 10 минут.
    pub fn create_device_link(&mut self, relays: Vec<String>, now_unix: u64) -> Result<(Invite, PendingInvite)> {
        self.create_invite(relays, now_unix, crate::device::LINK_TTL_SECS)
    }

    /// Запасной ключ (fallback) устройства: по нему все устройства собеседников
    /// открывают с ним сессии. Многоразовый; новый вызов выпускает новый, а
    /// предыдущий ещё работает (аккаунт держит два).
    pub fn new_fallback_key(&mut self) -> Result<[u8; 32]> {
        self.account.generate_fallback_key();
        let key = *self.account.fallback_key().values().next().ok_or(CoreError::SessionCreation)?;
        self.account.mark_keys_as_published();
        Ok(key.to_bytes())
    }

    /// Сессия с устройством, о котором рассказал его владелец: по ключу личности
    /// устройства и его запасному ключу. Адреса — общие для пары (`secret`, `role`).
    pub fn session_to_device(&self, device: [u8; 32], fallback: [u8; 32], secret: [u8; 32], role: Role) -> Result<Conversation> {
        let session = self
            .account
            .create_outbound_session(OLM_CONFIG, Curve25519PublicKey::from_bytes(device), Curve25519PublicKey::from_bytes(fallback))
            .map_err(|_| CoreError::SessionCreation)?;
        Ok(Conversation::new(session, role, device, AddressSecret::from_bytes(secret)))
    }

    /// Первое сообщение от устройства, которое открыло сессию по моему запасному ключу.
    /// Возвращает сессию и payload. Чьё это устройство — проверяет вызывающий
    /// (ключ личности — `Conversation::peer_identity`).
    pub fn session_from_device(&mut self, body: &[u8], secret: [u8; 32], role: Role) -> Result<(Conversation, Vec<u8>)> {
        let OlmMessage::PreKey(pre_key) = crate::session::decode_body(body)? else {
            return Err(CoreError::SessionCreation);
        };
        let their = pre_key.identity_key();
        let created = self
            .account
            .create_inbound_session(OLM_CONFIG, their, &pre_key)
            .map_err(|_| CoreError::SessionCreation)?;
        Conversation::from_first_message(created.session, role, their.to_bytes(), secret, &created.plaintext)
    }

    /// B принимает приглашение и сразу пишет первое сообщение.
    /// Возвращает разговор и пакет, который нужно отправить на релеи из приглашения.
    pub fn accept_invite(&self, invite: &Invite, first_message: &[u8], now_unix: u64) -> Result<(Conversation, Packet)> {
        if invite.is_expired(now_unix) {
            return Err(CoreError::InviteExpired);
        }
        let session = self
            .account
            .create_outbound_session(
                OLM_CONFIG,
                Curve25519PublicKey::from_bytes(invite.identity_key),
                Curve25519PublicKey::from_bytes(invite.one_time_key),
            )
            .map_err(|_| CoreError::SessionCreation)?;

        // Новый секрет пары: дальше пара общается на адресах, которых нет в приглашении.
        let mut pair_secret = [0u8; 32];
        OsRng.fill_bytes(&mut pair_secret);

        let mut conv = Conversation::new(session, Role::Invitee, invite.identity_key, AddressSecret::from_bytes(pair_secret));
        let address = invite_addresses(&invite.secret).address(Direction::ToInviter, epoch_of(now_unix, DEFAULT_EPOCH_SECS));
        let packet = conv.encrypt_handshake(address, &pair_secret, first_message)?;
        pair_secret.zeroize();
        Ok((conv, packet))
    }

    /// A получает первое сообщение по приглашению и завершает установку сессии.
    /// Одноразовый ключ при этом удаляется — второй ответ на то же приглашение не пройдёт.
    pub fn complete_invite(&mut self, pending: &PendingInvite, body: &[u8], now_unix: u64) -> Result<(Conversation, Vec<u8>)> {
        if pending.is_expired(now_unix) {
            return Err(CoreError::InviteExpired);
        }
        let OlmMessage::PreKey(pre_key) = crate::session::decode_body(body)? else {
            return Err(CoreError::NotAnInviteReply);
        };
        let their_identity = pre_key.identity_key();
        let created = self
            .account
            .create_inbound_session(OLM_CONFIG, their_identity, &pre_key)
            .map_err(|_| CoreError::SessionCreation)?;
        Conversation::from_handshake(created.session, their_identity.to_bytes(), &created.plaintext)
    }
}
