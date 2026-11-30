//! Пул релеев: каждое событие уходит на все релеи пары, входящие приходят
//! с любого из них, а дубли (одно событие с разных релеев) отбрасываются.
//!
//! Зачем несколько релеев: любой отдельный релей может лечь, тормозить через Tor
//! или отказать в обслуживании. Сообщение доходит, если жив хотя бы один.
//!
//! Каждое соединение живёт в своей задаче tokio: она одновременно читает из сокета
//! и выполняет команды пула, поэтому отправка не мешает приёму. Соединения
//! приходят уже готовыми (через Tor или напрямую в тестах) — пул не знает, как
//! они построены, и сам ничего не открывает.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use nostr::prelude::*;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use crate::error::{Result, TransportError};
use crate::relay::{Incoming, RelayConnection, PUBLISH_TIMEOUT};

/// Сколько последних идентификаторов событий помнить для отсева дублей.
const SEEN_LIMIT: usize = 4096;
/// Очередь команд одного соединения и общая очередь входящих.
const QUEUE: usize = 256;

enum Command {
    Publish(Box<Event>, oneshot::Sender<Result<()>>),
    Subscribe(SubscriptionId, Filter),
    Unsubscribe(SubscriptionId),
}

/// Что пришло в пул. `relay` — адрес релея, от которого пришло.
#[derive(Debug)]
pub enum PoolMessage {
    /// Новое (не виденное раньше ни с одного релея) событие по подписке.
    Event { relay: String, subscription: SubscriptionId, event: Box<Event> },
    /// Релей отдал всё сохранённое по подписке.
    EndOfStored { relay: String, subscription: SubscriptionId },
    /// Релей закрыл подписку (часто — требует авторизацию или ограничивает частоту).
    Closed { relay: String, subscription: SubscriptionId, reason: String },
    Notice { relay: String, message: String },
    /// Соединение с релеем оборвалось; релей выбывает из пула.
    Disconnected { relay: String },
}

/// Итог отправки: какие релеи приняли событие, какие нет и почему.
#[derive(Debug, Default)]
pub struct PublishReport {
    pub accepted: Vec<String>,
    pub failed: Vec<(String, TransportError)>,
    /// Сколько ждали ответа каждого принявшего релея.
    pub latency: Vec<(String, Duration)>,
}

/// Одна попытка отдать событие релею: сколько ждали ответа или почему не вышло.
pub type Attempt = (String, std::result::Result<Duration, TransportError>);

impl PublishReport {
    /// Событие принято хотя бы одним релеем — значит, у получателя есть шанс его забрать.
    pub fn delivered(&self) -> bool {
        !self.accepted.is_empty()
    }
}

pub struct RelayPool {
    links: Vec<(String, mpsc::Sender<Command>)>,
    tx: mpsc::Sender<PoolMessage>,
    rx: mpsc::Receiver<PoolMessage>,
    seen: HashSet<EventId>,
    seen_order: VecDeque<EventId>,
}

impl Default for RelayPool {
    fn default() -> Self {
        Self::new()
    }
}

impl RelayPool {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel(QUEUE);
        Self { links: Vec::new(), tx, rx, seen: HashSet::new(), seen_order: VecDeque::new() }
    }

    /// Добавляет готовое соединение. Дальше им владеет пул.
    pub fn add<S>(&mut self, conn: RelayConnection<S>)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let url = conn.url().to_string();
        let (cmd_tx, cmd_rx) = mpsc::channel(QUEUE);
        tokio::spawn(run_link(conn, cmd_rx, self.tx.clone()));
        self.links.push((url, cmd_tx));
    }

    /// Релеи, которые сейчас в пуле.
    pub fn relays(&self) -> Vec<String> {
        self.links.iter().map(|(u, _)| u.clone()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    /// Есть ли в пуле соединение с этим релеем.
    pub fn has(&self, relay: &str) -> bool {
        self.links.iter().any(|(u, _)| u == relay)
    }

    /// Подписка на всех релеях пула.
    pub async fn subscribe(&self, subscription: &SubscriptionId, filter: Filter) {
        for (_, link) in &self.links {
            let _ = link.send(Command::Subscribe(subscription.clone(), filter.clone())).await;
        }
    }

    /// Подписка только на релеях из `only` (тех, где мы читаем).
    pub async fn subscribe_on(&self, subscription: &SubscriptionId, filter: Filter, only: &[String]) {
        for (url, link) in &self.links {
            if only.contains(url) {
                let _ = link.send(Command::Subscribe(subscription.clone(), filter.clone())).await;
            }
        }
    }

    pub async fn unsubscribe(&self, subscription: &SubscriptionId) {
        for (_, link) in &self.links {
            let _ = link.send(Command::Unsubscribe(subscription.clone())).await;
        }
    }

    /// Отправляет событие на все релеи сразу и ждёт ответа каждого (не дольше
    /// [`PUBLISH_TIMEOUT`]). Своё событие пул запоминает, чтобы не принять его
    /// потом за входящее.
    pub async fn publish(&mut self, event: &Event) -> PublishReport {
        self.remember(event.id);
        self.send_to(event, None).await
    }

    /// То же, но только на релеи из `only` (где читает собеседник).
    pub async fn publish_to(&mut self, event: &Event, only: &[String]) -> PublishReport {
        self.remember(event.id);
        self.send_to(event, Some(only)).await
    }

    /// Одно событие — на **один** релей пула: `prefer` (по кругу), не принял —
    /// следующий. Для частей файла: каждая уходит один раз, а не на все релеи, —
    /// вдвое меньше трафика через Tor (и каждый релей видит лишь часть файла).
    /// Будущее не держит пул — таких можно запустить несколько сразу.
    pub fn publish_spread(&mut self, event: &Event, prefer: usize) -> impl std::future::Future<Output = bool> + Send + 'static {
        let all = self.relays();
        let attempts = self.publish_ranked(event, &all, prefer);
        async move { attempts.await.last().is_some_and(|(_, r)| r.is_ok()) }
    }

    /// Как [`publish_spread`](Self::publish_spread), но по кругу идут только релеи
    /// из `order` (лучшие — первыми), начиная с `prefer`. Возвращает все попытки:
    /// последняя удачная — та, что приняла событие.
    pub fn publish_ranked(&mut self, event: &Event, order: &[String], prefer: usize) -> impl std::future::Future<Output = Vec<Attempt>> + Send + 'static {
        self.remember(event.id);
        let ring: Vec<(String, mpsc::Sender<Command>)> =
            order.iter().filter_map(|u| self.links.iter().find(|(l, _)| l == u).cloned()).collect();
        let n = ring.len();
        let ring: Vec<_> = (0..n).map(|i| ring[(prefer + i) % n].clone()).collect();
        let event = Box::new(event.clone());
        async move {
            let mut attempts = Vec::new();
            for (url, link) in ring {
                let started = Instant::now();
                match publish_via(&link, event.clone()).await {
                    Ok(()) => {
                        attempts.push((url, Ok(started.elapsed())));
                        break;
                    }
                    Err(e) => attempts.push((url, Err(e))),
                }
            }
            attempts
        }
    }

    fn send_to(&self, event: &Event, only: Option<&[String]>) -> impl std::future::Future<Output = PublishReport> + 'static {
        let waits: Vec<_> = self
            .links
            .iter()
            .filter(|(url, _)| only.is_none_or(|o| o.contains(url)))
            .map(|(url, link)| {
                let url = url.clone();
                let link = link.clone();
                let event = Box::new(event.clone());
                async move {
                    let started = Instant::now();
                    let result = publish_via(&link, event).await;
                    (url, result, started.elapsed())
                }
            })
            .collect();
        async move {
            let mut report = PublishReport::default();
            for (url, result, waited) in join_all(waits).await {
                match result {
                    Ok(()) => {
                        report.latency.push((url.clone(), waited));
                        report.accepted.push(url);
                    }
                    Err(e) => report.failed.push((url, e)),
                }
            }
            report
        }
    }

    /// Следующее сообщение от любого релея. Дубли событий пропускаются.
    /// `None` — в пуле не осталось ни одного живого соединения.
    pub async fn next(&mut self) -> Option<PoolMessage> {
        loop {
            if self.links.is_empty() {
                // Дочитываем то, что успело прийти, и сообщаем, что пул пуст.
                return self.rx.try_recv().ok();
            }
            let msg = self.rx.recv().await?;
            match &msg {
                PoolMessage::Event { event, .. } => {
                    if !self.remember(event.id) {
                        continue;
                    }
                }
                PoolMessage::Disconnected { relay } => {
                    if let Some(i) = self.links.iter().position(|(u, _)| u == relay) {
                        self.links.remove(i);
                    }
                }
                _ => {}
            }
            return Some(msg);
        }
    }

    /// Запоминает событие; `false`, если оно уже встречалось.
    fn remember(&mut self, id: EventId) -> bool {
        if !self.seen.insert(id) {
            return false;
        }
        self.seen_order.push_back(id);
        if self.seen_order.len() > SEEN_LIMIT {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }
}

/// Задача одного соединения: читает релей и выполняет команды пула.
/// Событие одному релею; ждёт его ответа не дольше [`PUBLISH_TIMEOUT`].
async fn publish_via(link: &mpsc::Sender<Command>, event: Box<Event>) -> Result<()> {
    let (reply_tx, reply_rx) = oneshot::channel();
    if link.send(Command::Publish(event, reply_tx)).await.is_err() {
        return Err(TransportError::Disconnected);
    }
    match timeout(PUBLISH_TIMEOUT, reply_rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => Err(TransportError::Disconnected),
        Err(_) => Err(TransportError::Timeout),
    }
}

async fn run_link<S>(mut conn: RelayConnection<S>, mut commands: mpsc::Receiver<Command>, out: mpsc::Sender<PoolMessage>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let relay = conn.url().to_string();
    let mut waiting: HashMap<EventId, oneshot::Sender<Result<()>>> = HashMap::new();
    loop {
        tokio::select! {
            cmd = commands.recv() => {
                let ok = match cmd {
                    // Пул удалён — соединение больше не нужно.
                    None => break,
                    Some(Command::Publish(event, reply)) => {
                        // Те, кто перестал ждать (истёк срок), больше не нужны.
                        waiting.retain(|_, r| !r.is_closed());
                        match conn.send_event(&event).await {
                            Ok(()) => {
                                waiting.insert(event.id, reply);
                                true
                            }
                            Err(e) => {
                                let _ = reply.send(Err(e));
                                false
                            }
                        }
                    }
                    Some(Command::Subscribe(id, filter)) => conn.subscribe(&id, filter).await.is_ok(),
                    Some(Command::Unsubscribe(id)) => conn.unsubscribe(&id).await.is_ok(),
                };
                if !ok {
                    break;
                }
            }
            msg = conn.recv() => {
                let forward = match msg {
                    Err(_) => break,
                    Ok(Incoming::Ok { event_id, accepted, message }) => {
                        if let Some(reply) = waiting.remove(&event_id) {
                            let _ = reply.send(if accepted { Ok(()) } else { Err(TransportError::Rejected(message)) });
                        }
                        None
                    }
                    Ok(Incoming::Event { subscription, event }) => {
                        Some(PoolMessage::Event { relay: relay.clone(), subscription, event })
                    }
                    Ok(Incoming::EndOfStored(subscription)) => {
                        Some(PoolMessage::EndOfStored { relay: relay.clone(), subscription })
                    }
                    Ok(Incoming::Closed { subscription, reason }) => {
                        Some(PoolMessage::Closed { relay: relay.clone(), subscription, reason })
                    }
                    Ok(Incoming::Notice(message)) => Some(PoolMessage::Notice { relay: relay.clone(), message }),
                    Ok(Incoming::Other) => None,
                };
                if let Some(m) = forward {
                    if out.send(m).await.is_err() {
                        break;
                    }
                }
            }
        }
    }
    for (_, reply) in waiting {
        let _ = reply.send(Err(TransportError::Disconnected));
    }
    let _ = out.send(PoolMessage::Disconnected { relay }).await;
    conn.close().await;
}
