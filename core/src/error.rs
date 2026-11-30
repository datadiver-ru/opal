//! Ошибки ядра.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("приглашение повреждено или набрано с ошибкой")]
    InviteMalformed,
    #[error("приглашение от другой версии Опала ({0}) — обновите приложение")]
    InviteVersion(u8),
    #[error("срок приглашения истёк")]
    InviteExpired,
    #[error("в приглашении неверный адрес релея: {0}")]
    InviteRelay(String),
    #[error("пакет повреждён")]
    PacketMalformed,
    #[error("это не первое сообщение по приглашению")]
    NotAnInviteReply,
    #[error("не удалось установить защищённую сессию")]
    SessionCreation,
    #[error("не удалось расшифровать сообщение")]
    Decryption,
    #[error("не удалось зашифровать сообщение")]
    Encryption,
    #[error("неверный ключ хранилища или повреждённые данные")]
    Storage,
    #[error(transparent)]
    Padding(#[from] crate::padding::PaddingError),
}

pub type Result<T> = std::result::Result<T, CoreError>;
