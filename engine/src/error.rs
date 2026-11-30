use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error(transparent)]
    Store(#[from] opal_store::StoreError),
    #[error(transparent)]
    Core(#[from] opal_core::CoreError),
    #[error(transparent)]
    Transport(#[from] opal_transport::TransportError),
    #[error("нет такого контакта")]
    UnknownContact,
    #[error("сообщение слишком длинное")]
    TooLong,
    #[error("сообщение пустое")]
    Empty,
    #[error("движок остановлен")]
    Stopped,
    /// Это приглашение уже принято на этом устройстве — вот его контакт.
    #[error("это приглашение уже принято")]
    InviteUsed(opal_store::ContactId),
    #[error("такого таймера нет")]
    BadTimer,
    #[error("файл больше 20 МБ")]
    MediaTooLarge,
    #[error("файл повреждён")]
    MediaBroken,
    #[error("неизвестно, для какой страны нужны мосты")]
    NoCountry,
    #[error("Опал ещё не подключился к Tor")]
    Offline,
    #[error("это сообщение изменить нельзя")]
    CannotEdit,
    #[error("это может только создатель группы")]
    NotAdmin,
    #[error("в группе уже 50 участников")]
    GroupFull,
    /// Приглашать, создавать группы и привязывать устройства может только главное устройство.
    #[error("это можно только на главном устройстве")]
    NotMain,
    #[error("устройств уже пять")]
    TooManyDevices,
    #[error("закреплено уже пять чатов")]
    TooManyPinned,
    /// Привязать можно только новый камень — без контактов и групп.
    #[error("на этом устройстве уже есть переписки")]
    NotEmpty,
    /// Новое устройство ещё не в составе группы: создатель пока не добавил его ключ.
    #[error("это устройство ещё подключается к группе")]
    NotReady,
}

pub type Result<T> = std::result::Result<T, EngineError>;
