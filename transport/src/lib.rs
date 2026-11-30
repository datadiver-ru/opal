//! Транспорт Опала: доставка пакетов ядра через публичные Nostr-релеи.
//!
//! - [`envelope`] — упаковка пакета в обычное событие Nostr (NIP-59/NIP-44/NIP-40);
//! - [`relay`] — минимальный клиент одного релея (NIP-01) поверх WebSocket;
//! - [`pool`] — несколько релеев сразу: отправка на все, приём с любого, без дублей;
//! - [`tor`] — встроенный Tor (Arti): соединения с релеями идут только через него,
//!   с отдельной цепочкой на каждый контакт (docs/ARCHITECTURE.md, раздел 7).

pub mod bridges;
pub mod envelope;
pub mod error;
pub mod moat;
pub mod pool;
pub mod ptproc;
pub mod relay;
pub mod tor;

pub use error::{Result, TransportError};
pub use pool::{Attempt, PoolMessage, PublishReport, RelayPool};
pub use ptproc::PtProcesses;
pub use relay::{Incoming, RelayConnection};
pub use bridges::{BridgeKind, PluggableTransports, Route};
pub use tor::{Circuit, Tor, TorDirs, TorOptions, TorRelayConnection};
