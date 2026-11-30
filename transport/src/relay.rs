//! Соединение с одним Nostr-релеем (NIP-01) поверх WebSocket.
//!
//! Намеренно минимальный клиент: только EVENT, REQ, CLOSE и разбор ответов.
//! Никаких запросов NIP-11, никаких лишних заголовков, никаких метаданных о клиенте.
//!
//! Поток под WebSocket — обобщённый: сейчас это прямое TCP/TLS соединение,
//! на следующем этапе сюда подставится поток Tor (Arti), а логика не изменится.

use std::collections::VecDeque;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use nostr::prelude::*;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::error::{Result, TransportError};

/// Сколько ждать ответа релея на отправку события.
pub const PUBLISH_TIMEOUT: Duration = Duration::from_secs(15);
/// Предельный размер одного сообщения от релея: защита от переполнения памяти.
const MAX_MESSAGE: usize = 256 * 1024;
/// Сколько сообщений релея держать, пока `publish` ждёт подтверждения.
const MAX_BUFFERED: usize = 1024;

/// Что пришло от релея.
#[derive(Debug)]
pub enum Incoming {
    Event { subscription: SubscriptionId, event: Box<Event> },
    /// Релей отдал всё сохранённое по подписке; дальше пойдут только новые события.
    EndOfStored(SubscriptionId),
    /// Релей закрыл подписку (например, требует авторизацию или ограничивает частоту).
    Closed { subscription: SubscriptionId, reason: String },
    Notice(String),
    /// Подтверждение или отказ на отправленное событие.
    Ok { event_id: EventId, accepted: bool, message: String },
    /// Сообщения, которые нам не нужны (AUTH, COUNT и т.п.), — пропускаем.
    Other,
}

/// TLS: явно выбираем `ring` один раз на процесс (rustls сам не выбирает,
/// если в дереве зависимостей несколько поставщиков криптографии).
pub(crate) fn ensure_tls_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

pub struct RelayConnection<S> {
    ws: WebSocketStream<S>,
    url: String,
    /// Что пришло, пока `publish` ждал своего OK: отдаётся следующими вызовами `recv`.
    buffered: VecDeque<Incoming>,
}

impl RelayConnection<MaybeTlsStream<tokio::net::TcpStream>> {
    /// Прямое подключение — только для разработки и тестов: релей видит IP.
    /// В приложении соединения идут через Tor (следующий этап).
    pub async fn connect_direct(url: &str) -> Result<Self> {
        ensure_tls_provider();
        let (ws, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|e| TransportError::Connect(e.to_string()))?;
        Ok(Self { ws, url: url.to_string(), buffered: VecDeque::new() })
    }
}

impl<S> RelayConnection<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Подключение поверх готового потока (сюда придёт поток Tor).
    pub async fn connect_over(url: &str, stream: S) -> Result<RelayConnection<MaybeTlsStream<S>>>
    where
        S: Send + 'static,
    {
        ensure_tls_provider();
        let (ws, _) = tokio_tungstenite::client_async_tls(url, stream)
            .await
            .map_err(|e| TransportError::Connect(e.to_string()))?;
        Ok(RelayConnection { ws, url: url.to_string(), buffered: VecDeque::new() })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    async fn send(&mut self, msg: ClientMessage<'_>) -> Result<()> {
        self.ws
            .send(Message::Text(msg.as_json().into()))
            .await
            .map_err(|_| TransportError::Disconnected)
    }

    /// Отправляет событие, не дожидаясь ответа: подтверждение придёт через `recv`
    /// как [`Incoming::Ok`]. Нужно, когда одно соединение и пишет, и читает.
    pub async fn send_event(&mut self, event: &Event) -> Result<()> {
        self.send(ClientMessage::event(event.clone())).await
    }

    /// Отправляет событие и ждёт подтверждения от релея.
    /// Всё остальное, что релей пришлёт за это время, не теряется: его вернёт `recv`.
    pub async fn publish(&mut self, event: &Event) -> Result<()> {
        self.send_event(event).await?;
        let id = event.id;
        let wait = async {
            loop {
                match self.recv_wire().await? {
                    Incoming::Ok { event_id, accepted, message } if event_id == id => {
                        return if accepted { Ok(()) } else { Err(TransportError::Rejected(message)) };
                    }
                    other => {
                        if self.buffered.len() >= MAX_BUFFERED {
                            return Err(TransportError::Protocol);
                        }
                        self.buffered.push_back(other);
                    }
                }
            }
        };
        timeout(PUBLISH_TIMEOUT, wait).await.map_err(|_| TransportError::Timeout)?
    }

    /// Подписка на события по фильтру.
    pub async fn subscribe(&mut self, subscription: &SubscriptionId, filter: Filter) -> Result<()> {
        self.send(ClientMessage::req(subscription.clone(), vec![filter])).await
    }

    pub async fn unsubscribe(&mut self, subscription: &SubscriptionId) -> Result<()> {
        self.send(ClientMessage::close(subscription.clone())).await
    }

    /// Следующее сообщение от релея.
    pub async fn recv(&mut self) -> Result<Incoming> {
        if let Some(msg) = self.buffered.pop_front() {
            return Ok(msg);
        }
        self.recv_wire().await
    }

    /// Следующее сообщение прямо из сокета, минуя буфер.
    async fn recv_wire(&mut self) -> Result<Incoming> {
        loop {
            let msg = self.ws.next().await.ok_or(TransportError::Disconnected)?.map_err(|_| TransportError::Disconnected)?;
            let text = match msg {
                Message::Text(t) => t,
                Message::Close(_) => return Err(TransportError::Disconnected),
                // Ping/Pong обрабатывает tungstenite; двоичные кадры Nostr не использует.
                _ => continue,
            };
            if text.len() > MAX_MESSAGE {
                return Err(TransportError::Protocol);
            }
            let parsed = RelayMessage::from_json(text.as_str()).map_err(|_| TransportError::Protocol)?;
            return Ok(match parsed {
                RelayMessage::Event { subscription_id, event } => {
                    Incoming::Event { subscription: subscription_id.into_owned(), event: Box::new(event.into_owned()) }
                }
                RelayMessage::EndOfStoredEvents(id) => Incoming::EndOfStored(id.into_owned()),
                RelayMessage::Closed { subscription_id, message } => {
                    Incoming::Closed { subscription: subscription_id.into_owned(), reason: message.into_owned() }
                }
                RelayMessage::Notice(m) => Incoming::Notice(m.into_owned()),
                RelayMessage::Ok { event_id, status, message } => {
                    Incoming::Ok { event_id, accepted: status, message: message.into_owned() }
                }
                _ => Incoming::Other,
            });
        }
    }

    pub async fn close(mut self) {
        let _ = self.ws.close(None).await;
    }
}
