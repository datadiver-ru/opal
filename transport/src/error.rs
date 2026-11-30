use thiserror::Error;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("конверт: {0}")]
    Envelope(&'static str),
    #[error("не удалось подключиться к релею: {0}")]
    Connect(String),
    #[error("соединение с релеем оборвалось")]
    Disconnected,
    #[error("релей не ответил вовремя")]
    Timeout,
    #[error("релей отклонил событие: {0}")]
    Rejected(String),
    #[error("релей прислал непонятный ответ")]
    Protocol,
    #[error("Tor: {0}")]
    Tor(String),
    #[error("адрес релея: {0}")]
    RelayUrl(String),
}

pub type Result<T> = std::result::Result<T, TransportError>;
