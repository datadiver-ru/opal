use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    /// Неверный PIN или ключ устройства. Намеренно одна ошибка на оба случая.
    #[error("неверный PIN или ключ устройства")]
    WrongKey,
    #[error("хранилище повреждено")]
    Corrupt,
    #[error("хранилище уже создано")]
    AlreadyExists,
    #[error("хранилище не найдено")]
    NotFound,
    /// Введён PIN под принуждением. Приложение молча уничтожает данные
    /// ([`crate::Store::destroy`]) и открывает новое пустое хранилище.
    #[error("PIN под принуждением")]
    Duress,
    #[error("PIN под принуждением должен отличаться от обычного")]
    DuressSameAsPin,
    #[error("база данных: {0}")]
    Database(#[from] rusqlite::Error),
    #[error(transparent)]
    Core(#[from] opal_core::CoreError),
}

pub type Result<T> = std::result::Result<T, StoreError>;
