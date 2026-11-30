//! Задача одного контакта (одного неотвеченного приглашения или одной группы).
//!
//! У каждой — своя цепочка Tor и свои соединения с релеями. Задача одна владеет
//! Olm-сессией контакта: шифрование, расшифровка и сохранение идут по очереди,
//! без гонок. Приглашение, на которое пришёл ответ, превращается в контакт прямо
//! в этой же задаче, на тех же соединениях. Группа устроена так же, только
//! шифрует ключом отправителя и пишет на общий адрес (group.rs).

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};

use nostr::prelude::{Event, SubscriptionId};
use opal_core::group::GroupReceiver;
use opal_core::session::listening_for;
use opal_core::{Invite, Packet};
use opal_store::{
    Chat, Contact, ContactId, ContactStub, Delivery, Group, MediaInfo, MediaOwner, Member, Message, MessageMeta, Outgoing, OwnDevices,
    PendingRecord, Reply,
};
use rand_core::{OsRng, RngCore};
use opal_transport::{envelope, Attempt, Circuit, PoolMessage, RelayPool, TransportError};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{interval, Instant, MissedTickBehavior};

use crate::device::{self, LINK_ID};
use crate::error::{EngineError, Result};
use crate::net::{connect_all, Ready};
use crate::media::{self, MEDIA_CHUNK};
use crate::group::{self as groups, clean};
use crate::payload::{self, GroupState, Payload};
use crate::{now, EngineEvent, Inner, MediaDraft, MAX_MEDIA};

/// Запас при догрузке после перезапуска: события могли прийти на релей с опозданием.
const SYNC_MARGIN_SECS: u64 = 2 * 60 * 60;
/// Сколько частей фото или видео одновременно в пути (по ~55 КБ каждая). Как
/// только одна подтвердилась, уходит следующая — без пауз на медленный релей.
/// Пока части летят, задача принимает входящие и команды, а новые сообщения
/// уходят раньше частей — чат не замирает, пока грузится файл.
const WINDOW: usize = 8;
/// Сколько раз просить потерянные части одного файла.
const MAX_ASKS: u8 = 5;
/// Событие больше этого релеи не примут (strfry по умолчанию — 64 КиБ). Такие
/// лежат в очереди только со старых версий (верхняя корзина была 60 КиБ):
/// не ждём их вечно, а сразу отмечаем «не отправлено».
const MAX_EVENT_JSON: usize = 60 * 1024;
/// Больше частей у файла быть не может (20 МБ).
const MAX_CHUNKS: u32 = MAX_MEDIA.div_ceil(MEDIA_CHUNK as usize) as u32;

pub(crate) enum PeerState {
    Pending(PendingRecord),
    Contact(Box<Contact>),
    Group(Box<Group>),
    /// Свой канал моих устройств.
    Own(Box<OwnDevices>),
    /// Контакт на только что привязанном устройстве: ждём «привет» собеседника.
    Stub(Box<ContactStub>),
}

impl PeerState {
    /// Где я читаю (подписка).
    fn read_relays(&self) -> &[String] {
        match self {
            PeerState::Pending(p) => &p.relays,
            PeerState::Contact(c) => &c.relays,
            PeerState::Group(g) => &g.relays,
            PeerState::Own(o) => &o.relays,
            PeerState::Stub(s) => &s.relays,
        }
    }

    /// Где читает собеседник (туда отправляем).
    fn write_relays(&self) -> &[String] {
        match self {
            PeerState::Pending(p) => &p.relays,
            PeerState::Contact(c) => &c.peer_relays,
            PeerState::Group(g) => &g.relays,
            PeerState::Own(o) => &o.relays,
            PeerState::Stub(s) => &s.peer_relays,
        }
    }

    /// Все релеи пары, к которым нужно соединение.
    fn all_relays(&self) -> Vec<String> {
        let mut out = self.read_relays().to_vec();
        for r in self.write_relays() {
            if !out.contains(r) {
                out.push(r.clone());
            }
        }
        out
    }

    /// Адреса, которые сейчас нужно слушать. У группы после смены состава —
    /// ещё и адреса прежнего секрета, пока не истёк их срок. У пары, когда у меня
    /// есть другие устройства, — и моё направление: там части моих файлов.
    fn listening(&self, t: u64, own_multi: bool) -> Vec<[u8; 32]> {
        match self {
            PeerState::Pending(p) => p.invite.listening_addresses(t).to_vec(),
            PeerState::Own(o) => device::own_listening(o, t),
            PeerState::Stub(s) => device::stub_listening(s, t),
            PeerState::Contact(c) => {
                let mut out = c.conversation.listening_addresses(t).to_vec();
                if let Some((old, until)) = c.previous.filter(|(_, until)| *until > t) {
                    let _ = until;
                    out.extend(listening_for(&old, c.conversation.role(), t));
                }
                if own_multi {
                    out.extend(c.conversation.sending_addresses(t));
                }
                out
            }
            PeerState::Group(g) => {
                let mut out = g.secret.listening_addresses(t).to_vec();
                if let Some((old, until)) = &g.previous {
                    if *until > t {
                        out.extend(old.listening_addresses(t));
                    }
                }
                out
            }
        }
    }

    /// С какого момента забирать события с релея.
    fn since(&self) -> u64 {
        match self {
            PeerState::Pending(p) => p.created_at,
            PeerState::Contact(c) => c.synced_until.saturating_sub(SYNC_MARGIN_SECS),
            PeerState::Group(g) => g.synced_until.saturating_sub(SYNC_MARGIN_SECS),
            PeerState::Own(o) => o.synced_until.saturating_sub(SYNC_MARGIN_SECS),
            PeerState::Stub(s) => s.added_at.saturating_sub(SYNC_MARGIN_SECS),
        }
    }

    /// Переписка для сохранения вместе с исходящим.
    fn chat(&self) -> Option<Chat<'_>> {
        match self {
            PeerState::Contact(c) => Some(Chat::Contact(c)),
            PeerState::Group(g) => Some(Chat::Group(g)),
            _ => None,
        }
    }
}

pub(crate) enum Cmd {
    Send { text: String, quote: Option<i64>, reply: oneshot::Sender<Result<Message>> },
    Edit { seq: i64, text: String, reply: oneshot::Sender<Result<Message>> },
    React { seq: i64, emoji: String, reply: oneshot::Sender<Result<Message>> },
    Rename { name: String, reply: oneshot::Sender<Result<()>> },
    SetTimer { secs: u32, reply: oneshot::Sender<Result<Message>> },
    SendMedia { draft: Box<MediaDraft>, reply: oneshot::Sender<Result<Message>> },
    DeleteMessage { seq: i64, everyone: bool, reply: oneshot::Sender<Result<()>> },
    /// Служебное сообщение контакту (о группе): зашифровать и отправить.
    Control { payload: Vec<u8> },
    /// Группе (у создателя): позванный согласился.
    GroupJoined { contact: ContactId, identity: [u8; 32], nick: String, key: Vec<u8> },
    /// Группе (у создателя): участник вышел или позванный отказался.
    GroupLeft { contact: ContactId, identity: [u8; 32] },
    /// Группе: новый состав от создателя.
    GroupState { from: [u8; 32], state: Box<GroupState> },
    /// Группе: создатель убрал меня или распустил группу.
    GroupRemoved { from: [u8; 32], version: u32 },
    GroupInvite { contact: ContactId, reply: oneshot::Sender<Result<()>> },
    GroupRemove { identity: [u8; 32], reply: oneshot::Sender<Result<()>> },
    GroupLeave { reply: oneshot::Sender<Result<()>> },
    /// Своему каналу: зашифровать для моих устройств и отправить.
    OwnSend { payload: Vec<u8> },
    /// Своему каналу (на главном): привязать устройство по его ссылке.
    Link { invite: Box<Invite>, name: String, reply: oneshot::Sender<Result<()>> },
    /// Своему каналу (на главном): отвязать устройство, пары — на новые секреты.
    Unlink { identity: [u8; 32], pairs: Vec<(ContactId, [u8; 32])>, reply: oneshot::Sender<Result<()>> },
    /// Паре (на главном): моё устройство отвязано — собеседнику новый секрет пары.
    Rotate { removed: [u8; 32], secret: [u8; 32] },
    /// Паре (на другом моём устройстве): главное перевело пару на новый секрет.
    NewSecret { secret: [u8; 32] },
    /// Паре: копия того, что я отправил с другого своего устройства.
    Copy { event: [u8; 32], at: u64, payload: Vec<u8> },
    /// Группе (у создателя): ключи всех устройств участника.
    GroupKeys { from: [u8; 32], keys: Vec<Vec<u8>> },
    /// Группе (на главном): у меня появилось или отвязано устройство с этим ключом.
    OwnKey { add: Option<Vec<u8>>, remove: Option<Vec<u8>> },
    /// Паре (на связанном): главное сменило релеи пары.
    SetRelays { relays: Vec<String>, peer_relays: Vec<String> },
}

struct Sub {
    id: SubscriptionId,
    addresses: Vec<[u8; 32]>,
    /// Когда подписались: после EOSE всё до этого момента уже забрано.
    started: u64,
}

type Connecting = JoinHandle<Vec<(String, std::result::Result<Ready, TransportError>)>>;

type Flight = Pin<Box<dyn Future<Output = (Outgoing, Vec<Attempt>)> + Send>>;

/// Входящий файл, который ещё грузится.
struct Track {
    seq: i64,
    chunks: u32,
    /// Когда пришло что-то новое (или когда последний раз просили).
    last: Instant,
    asks: u8,
}

struct Peer {
    inner: Arc<Inner>,
    id: ContactId,
    state: PeerState,
    pool: RelayPool,
    circuit: Circuit,
    sub: Option<Sub>,
    /// Части файлов в пути и их (номер сообщения, часть).
    flying: FuturesUnordered<Flight>,
    flying_ids: HashSet<(i64, u32)>,
    /// Части, ждущие отправки (из последнего чтения очереди).
    waiting: VecDeque<Outgoing>,
    /// Сколько событий каждого сообщения ещё в очереди.
    left: HashMap<i64, u32>,
    /// Сообщения, брошенные в этом заходе: их части тоже не отправляются.
    failed: HashSet<i64>,
    /// Релеи не приняли часть — новые не подкладываем до следующего захода.
    parts_paused: bool,
    /// Входящие файлы в пути (по id файла).
    incoming: HashMap<[u8; 16], Track>,
    /// Релеи пары сменились — подключиться к новым, не дожидаясь паузы.
    reconnect: bool,
    /// Когда последний раз проверяли здоровье релеев пары.
    mended: Option<Instant>,
    /// Когда отправить следующую пустышку.
    cover_at: Option<Instant>,
    /// Отложенная отправка очереди (ответ собеседнику — со случайной задержкой).
    flush_at: Option<Instant>,
    /// Когда последний раз думали, не поделиться ли мостами.
    bridges_checked: Option<Instant>,
    /// Мой ключ личности (этого устройства): метки и сессии пар.
    me: [u8; 32],
    /// Ключ человека (главного устройства): кто я в группах.
    person: [u8; 32],
    /// Задача больше не нужна (вышел из группы).
    stop: bool,
}

pub(crate) async fn run(inner: Arc<Inner>, id: ContactId, state: PeerState, mut cmds: mpsc::Receiver<Cmd>) {
    let mut peer = Peer {
        inner,
        id,
        state,
        pool: RelayPool::new(),
        circuit: Circuit::new(),
        sub: None,
        flying: FuturesUnordered::new(),
        flying_ids: HashSet::new(),
        waiting: VecDeque::new(),
        left: HashMap::new(),
        failed: HashSet::new(),
        parts_paused: false,
        incoming: HashMap::new(),
        reconnect: false,
        mended: None,
        cover_at: None,
        flush_at: None,
        bridges_checked: None,
        me: [0; 32],
        person: [0; 32],
        stop: false,
    };
    peer.me = peer.inner.me();
    peer.person = peer.inner.person();
    peer.track_unfinished();
    let Some(mut net) = peer.inner.wait_net().await else { return };
    // Сеть может смениться на ходу (Опал перешёл со Snowflake на свежий WebTunnel).
    let mut net_rx = peer.inner.net.subscribe();
    let mut next_net = None;
    let config = peer.inner.config.clone();

    let mut connecting: Option<Connecting> = None;
    let mut retry_at = Instant::now();
    let mut backoff = config.reconnect_min;
    let mut tick = interval(config.tick);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        // Новая сеть: переезжаем, когда ничего не отправляется и не подключается, —
        // чтобы не оборвать файл на полпути. Соединения с релеями — заново, через неё.
        if next_net.is_some() && connecting.is_none() && peer.flying.is_empty() && peer.waiting.is_empty() {
            net = next_net.take().expect("next_net");
            peer.pool = RelayPool::new();
            peer.sub = None;
            peer.circuit.renew();
            backoff = config.reconnect_min;
            retry_at = Instant::now();
        }
        if std::mem::take(&mut peer.reconnect) {
            retry_at = Instant::now();
        }
        // Нужны соединения — запускаем их в отдельной задаче, чтобы не замирать на десятки секунд.
        if connecting.is_none() && Instant::now() >= retry_at {
            let have = peer.pool.relays();
            let missing: Vec<String> = peer.inner.targets(&peer.state.all_relays()).into_iter().filter(|u| !have.contains(u)).collect();
            if !missing.is_empty() {
                connecting = Some(tokio::spawn(connect_all(net.clone(), missing, peer.circuit.clone())));
            }
        }
        let next_retry = retry_at;

        tokio::select! {
            cmd = cmds.recv() => {
                let Some(cmd) = cmd else { return };
                peer.command(cmd).await;
                if peer.stop {
                    peer.inner.peers.lock().expect("peers").remove(&peer.id);
                    return;
                }
            }
            done = async {
                match connecting.as_mut() {
                    Some(h) => h.await.unwrap_or_default(),
                    None => std::future::pending().await,
                }
            }, if connecting.is_some() => {
                connecting = None;
                let mut added = false;
                // Неудачи виним на релеи, только если сеть в целом работает:
                // кто-то из релеев отвечает (уже в пуле или подключился сейчас).
                let network_works = !peer.pool.is_empty() || done.iter().any(|(_, r)| r.is_ok());
                let t = now();
                for (relay, result) in done {
                    match result {
                        Ok(ready) => {
                            ready(&mut peer.pool);
                            added = true;
                            peer.inner.health.lock().expect("health").connected(&relay, true, t);
                            peer.inner.emit(EngineEvent::Relay { contact: peer.id, relay, connected: true });
                        }
                        Err(_) => {
                            if network_works {
                                peer.inner.health.lock().expect("health").connected(&relay, false, t);
                            }
                            peer.inner.emit(EngineEvent::Relay { contact: peer.id, relay, connected: false });
                        }
                    }
                }
                if peer.pool.is_empty() {
                    // Ни одного релея: пауза растёт, цепочка — новая (вдруг дело в выходном узле).
                    retry_at = Instant::now() + backoff;
                    backoff = (backoff * 2).min(config.reconnect_max);
                    peer.circuit.renew();
                } else {
                    backoff = config.reconnect_min;
                    retry_at = Instant::now() + config.relay_retry;
                }
                if added {
                    peer.subscribe().await;
                    peer.flush().await;
                }
            }
            msg = peer.pool.next(), if !peer.pool.is_empty() => {
                match msg {
                    Some(PoolMessage::Event { event, .. }) => {
                        if !peer.on_event(&event).await {
                            return;
                        }
                    }
                    Some(PoolMessage::EndOfStored { subscription, .. }) => peer.on_end_of_stored(&subscription),
                    Some(PoolMessage::Disconnected { relay }) => {
                        peer.inner.emit(EngineEvent::Relay { contact: peer.id, relay, connected: false });
                        retry_at = retry_at.min(Instant::now() + backoff);
                    }
                    Some(PoolMessage::Closed { .. }) | Some(PoolMessage::Notice { .. }) | None => {}
                }
            }
            Some((item, attempts)) = peer.flying.next(), if !peer.flying.is_empty() => peer.landed(item, attempts),
            Ok(()) = net_rx.changed() => {
                if let Some(n) = net_rx.borrow_and_update().clone() {
                    next_net = Some(n);
                }
            }
            _ = tokio::time::sleep_until(next_retry), if connecting.is_none() && next_retry > Instant::now() => {}
            _ = tokio::time::sleep_until(peer.flush_at.unwrap_or_else(Instant::now)), if peer.flush_at.is_some() => {
                peer.flush_at = None;
                peer.flush().await;
            }
            _ = tick.tick() => {
                if !peer.on_tick().await {
                    return;
                }
            }
        }
    }
}

impl Peer {
    async fn command(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Edit { seq, text, reply } => {
                let result = self.edit(seq, &text);
                let ok = result.is_ok();
                let _ = reply.send(result);
                if ok {
                    self.flush().await;
                }
            }
            Cmd::React { seq, emoji, reply } => {
                let result = self.react(seq, &emoji);
                let ok = result.is_ok();
                let _ = reply.send(result);
                if ok {
                    self.flush().await;
                }
            }
            Cmd::Send { text, quote, reply } => {
                let result = self.send(&text, quote);
                let ok = result.is_ok();
                let _ = reply.send(result);
                if ok {
                    self.flush().await;
                }
            }
            Cmd::Rename { name, reply } => {
                let result = match &mut self.state {
                    PeerState::Contact(c) => {
                        let changed = c.name != name;
                        c.name = name;
                        let saved = self.inner.store.lock().expect("store").put_contact(c).map_err(EngineError::from);
                        if changed && saved.is_ok() {
                            self.inner.tell_own(&device::ToOwn::Renamed { chat: c.id, name: c.name.clone() });
                        }
                        saved
                    }
                    PeerState::Stub(s) => {
                        s.name = name;
                        self.inner.store.lock().expect("store").put_contact_stub(s).map_err(EngineError::from)
                    }
                    PeerState::Own(_) => Err(EngineError::UnknownContact),
                    PeerState::Pending(p) => {
                        p.name = name;
                        self.inner.store.lock().expect("store").put_pending(p).map_err(EngineError::from)
                    }
                    PeerState::Group(g) if g.admin == self.person && !g.left && self.inner.devices().main => {
                        g.name = clean(&name, payload::MAX_GROUP_NAME, &g.name);
                        g.version += 1;
                        let saved = self.inner.store.lock().expect("store").put_group(g).map_err(EngineError::from);
                        if saved.is_ok() {
                            broadcast(&self.inner, self.person, g, &[]);
                            groups::group_changed(&self.inner, g);
                        }
                        saved
                    }
                    PeerState::Group(_) => Err(EngineError::NotAdmin),
                };
                let _ = reply.send(result);
            }
            Cmd::SetTimer { secs, reply } => {
                let result = self.set_timer(secs);
                let ok = result.is_ok();
                let _ = reply.send(result);
                if ok {
                    self.flush().await;
                }
            }
            Cmd::SendMedia { draft, reply } => {
                let result = self.send_media(*draft);
                let ok = result.is_ok();
                let _ = reply.send(result);
                if ok {
                    self.flush().await;
                }
            }
            Cmd::DeleteMessage { seq, everyone, reply } => {
                let result = self.delete_message(seq, everyone);
                let queued = matches!(result, Ok(true));
                let _ = reply.send(result.map(|_| ()));
                if queued {
                    self.flush().await;
                }
            }
            Cmd::Control { payload } => {
                let me = self.me;
                if let PeerState::Contact(contact) = &mut self.state {
                    let t = now();
                    if let Ok(packet) = device::seal_contact(contact, &me, &payload, t) {
                        if let Ok(event) = envelope::wrap(&packet, t, self.inner.config.event_ttl.as_secs()) {
                            let _ = self.inner.store.lock().expect("store").queue_control(contact, t, &event.as_json());
                        }
                    }
                    self.flush().await;
                }
            }
            Cmd::GroupJoined { contact, identity, nick, key } => self.group_joined(contact, identity, &nick, key).await,
            Cmd::GroupLeft { contact, identity } => self.group_left(contact, identity).await,
            Cmd::GroupState { from, state } => self.group_state(from, &state).await,
            Cmd::GroupRemoved { from, version } => self.group_removed(from, version),
            Cmd::GroupInvite { contact, reply } => {
                let _ = reply.send(self.group_invite(contact));
            }
            Cmd::GroupRemove { identity, reply } => {
                let result = self.group_remove(identity);
                let ok = result.is_ok();
                let _ = reply.send(result);
                if ok {
                    self.subscribe().await;
                }
            }
            Cmd::GroupLeave { reply } => {
                let _ = reply.send(self.group_leave());
            }
            Cmd::OwnSend { payload } => {
                if let PeerState::Own(o) = &mut self.state {
                    device::queue_own(&self.inner, o, &self.me, &payload, now());
                    self.flush().await;
                }
            }
            Cmd::Link { invite, name, reply } => {
                let result = match &mut self.state {
                    PeerState::Own(o) => device::link(&self.inner, o, &invite, &name, now()),
                    _ => Err(EngineError::NotMain),
                };
                let ok = result.is_ok();
                let _ = reply.send(result);
                if ok {
                    // Ответ уйдёт и на релеи из ссылки: к ним — новые соединения.
                    self.reconnect = true;
                    self.flush().await;
                }
            }
            Cmd::Unlink { identity, pairs, reply } => {
                let result = match &mut self.state {
                    PeerState::Own(o) => device::unlink(&self.inner, o, identity, pairs, now()),
                    _ => Err(EngineError::NotMain),
                };
                let ok = result.is_ok();
                let _ = reply.send(result);
                if ok {
                    self.flush().await;
                    self.subscribe().await;
                }
            }
            Cmd::Rotate { removed, secret } => self.rotate(removed, secret).await,
            Cmd::NewSecret { secret } => self.new_secret(secret).await,
            Cmd::Copy { event, at, payload } => self.on_copy(&event, at, &payload),
            Cmd::GroupKeys { from, keys } => self.group_keys(from, &keys).await,
            Cmd::OwnKey { add, remove } => self.own_key(add, remove).await,
            Cmd::SetRelays { relays, peer_relays } => self.set_relays(relays, peer_relays).await,
        }
    }

    /// Релеи пары с главного: слушать и писать там же, где оно.
    async fn set_relays(&mut self, relays: Vec<String>, peer_relays: Vec<String>) {
        let ok = |l: &[String]| !l.is_empty() && l.len() <= payload::MAX_RELAYS;
        if !ok(&relays) || !ok(&peer_relays) {
            return;
        }
        let changed = {
            let store = self.inner.store.lock().expect("store");
            match &mut self.state {
                PeerState::Contact(c) if c.relays != relays || c.peer_relays != peer_relays => {
                    (c.relays, c.peer_relays) = (relays, peer_relays);
                    let _ = store.put_contact(c);
                    true
                }
                // Собеседник ещё не отозвался здесь — заготовка переезжает тоже.
                PeerState::Stub(s) if s.relays != relays || s.peer_relays != peer_relays => {
                    (s.relays, s.peer_relays) = (relays, peer_relays);
                    let _ = store.put_contact_stub(s);
                    true
                }
                _ => false,
            }
        };
        if !changed {
            return;
        }
        self.reconnect = true;
        self.subscribe().await;
    }

    /// Главное: другим моим устройствам — где теперь живёт пара.
    fn share_relays(&self) {
        if let PeerState::Contact(c) = &self.state {
            if self.inner.devices().main {
                self.inner.tell_own(&device::ToOwn::Relays { chat: c.id, relays: c.relays.clone(), peer_relays: c.peer_relays.clone() });
            }
        }
    }

    /// На главном: ключи моих устройств в группе поменялись — создателю (или себе, если создатель я).
    async fn own_key(&mut self, add: Option<Vec<u8>>, remove: Option<Vec<u8>>) {
        if !self.inner.devices().main {
            return;
        }
        let person = self.person;
        let PeerState::Group(g) = &mut self.state else { return };
        if g.left || g.version == 0 {
            return;
        }
        let mut keys: Vec<Vec<u8>> = g.members.iter().filter(|m| m.identity == person).map(|m| m.key.clone()).collect();
        if let Some(k) = add.filter(|k| !keys.contains(k)) {
            keys.push(k);
        }
        if let Some(k) = remove {
            keys.retain(|x| *x != k);
        }
        if g.admin == person {
            self.group_keys(person, &keys).await;
        } else if let Some(via) = g.via {
            self.inner.control(via, payload::group_keys(&g.id.0, &keys));
        }
    }

    /// У создателя: новые ключи устройств участника.
    async fn group_keys(&mut self, from: [u8; 32], keys: &[Vec<u8>]) {
        if !self.inner.devices().main {
            return;
        }
        let me = self.person;
        let PeerState::Group(g) = &mut self.state else { return };
        if g.admin != me || g.left || !groups::apply_keys(g, &from, keys, now()) {
            return;
        }
        if self.inner.store.lock().expect("store").put_group(g).is_err() {
            return;
        }
        broadcast(&self.inner, me, g, &[]);
        groups::group_changed(&self.inner, g);
        self.subscribe().await;
    }

    // --- Несколько устройств ---

    fn listening(&self, t: u64) -> Vec<[u8; 32]> {
        self.state.listening(t, self.inner.own_multi())
    }

    /// На главном: моё устройство отвязали. Собеседнику — «убрано» и новый секрет
    /// (по старому адресу), сами — на новый.
    async fn rotate(&mut self, removed: [u8; 32], secret: [u8; 32]) {
        let me = self.me;
        let PeerState::Contact(c) = &mut self.state else { return };
        let t = now();
        let notice = device::to_contact(&device::ToContact::Removed { identity: removed, secret });
        if let Ok(packet) = device::seal_contact(c, &me, &notice, t) {
            if let Ok(event) = envelope::wrap(&packet, t, self.inner.config.event_ttl.as_secs()) {
                let _ = self.inner.store.lock().expect("store").queue_control(c, t, &event.as_json());
            }
        }
        device::move_pair(c, secret, t);
        let _ = self.inner.store.lock().expect("store").put_contact(c);
        self.flush().await;
        self.reconnect = true;
        self.subscribe().await;
    }

    /// На другом моём устройстве: пара переехала на новый секрет.
    async fn new_secret(&mut self, secret: [u8; 32]) {
        let t = now();
        match &mut self.state {
            PeerState::Contact(c) => {
                device::move_pair(c, secret, t);
                let _ = self.inner.store.lock().expect("store").put_contact(c);
            }
            PeerState::Stub(s) => {
                s.secret = secret;
                let _ = self.inner.store.lock().expect("store").put_contact_stub(s);
            }
            _ => return,
        }
        self.subscribe().await;
    }

    /// Копия моего события с другого моего устройства: записать как отправленное.
    fn on_copy(&mut self, event: &[u8; 32], at: u64, data: &[u8]) {
        let meta_for = |ttl: u32| MessageMeta { expires_at: expiry(at, ttl), ..Default::default() };
        let mut store = self.inner.store.lock().expect("store");
        let (text, meta) = match payload::decode(data) {
            Some(Payload::Text { text, ttl }) => (text, meta_for(ttl)),
            Some(Payload::Reply { text, ttl, event: e, mine, quote }) => {
                (text, MessageMeta { reply: Some(Reply { event: e, mine, quote, author: None }), ..meta_for(ttl) })
            }
            Some(Payload::Media { info, caption, ttl }) => (caption, MessageMeta { media: Some(info), ..meta_for(ttl) }),
            Some(Payload::Timer(secs)) => {
                match &mut self.state {
                    PeerState::Contact(c) => {
                        c.timer = secs;
                        let _ = store.put_contact(c);
                    }
                    PeerState::Stub(s) => {
                        s.timer = secs;
                        let _ = store.put_contact_stub(s);
                    }
                    _ => {}
                }
                (String::new(), MessageMeta { timer: Some(secs), ..meta_for(secs) })
            }
            Some(Payload::Edit { event: target, text }) => {
                if let Ok(Some(msg)) = store.apply_copy_edit(self.id, &target, &text) {
                    drop(store);
                    self.inner.emit(EngineEvent::Edited(msg));
                }
                return;
            }
            Some(Payload::React { event: target, emoji }) => {
                let person = self.person;
                if let Ok(Some(msg)) = store.apply_reaction(self.id, &target, &person, true, &emoji, None) {
                    drop(store);
                    self.inner.emit(EngineEvent::Edited(msg));
                }
                return;
            }
            Some(Payload::Delete { event: target, .. }) => {
                if let Ok(Some(seq)) = store.apply_copy_delete(self.id, &target) {
                    drop(store);
                    self.inner.emit(EngineEvent::Deleted { contact: self.id, seq });
                }
                return;
            }
            _ => return,
        };
        if let Ok(Some(msg)) = store.record_copy(self.id, event, at, &text, meta) {
            drop(store);
            self.inner.note_expiry(msg.expires_at);
            self.inner.emit(EngineEvent::Message(msg));
        }
    }

    // --- Группа: состав ---

    /// У создателя: позванный согласился (или участник прислал новый ключ).
    async fn group_joined(&mut self, contact: ContactId, identity: [u8; 32], nick: &str, key: Vec<u8>) {
        if !self.inner.devices().main {
            return;
        }
        let me = self.person;
        let PeerState::Group(g) = &mut self.state else { return };
        if g.admin != me || g.left || identity == me {
            return;
        }
        let invited = g.invited.iter().any(|(c, _)| *c == contact);
        let known = g.members.iter().any(|m| m.identity == identity);
        if !(invited || known) || (!known && groups::people(g) >= payload::MAX_MEMBERS) {
            return;
        }
        let Ok(receiver) = GroupReceiver::from_key(&key) else { return };
        g.invited.retain(|(c, _)| *c != contact);
        g.members.retain(|m| m.identity != identity);
        g.members.push(Member { identity, nick: clean(nick, payload::MAX_NICK, "?"), key, receiver });
        groups::rotate(g, now());
        if self.inner.store.lock().expect("store").put_group(g).is_err() {
            return;
        }
        broadcast(&self.inner, me, g, &[]);
        groups::group_changed(&self.inner, g);
        self.subscribe().await;
    }

    /// У создателя: участник вышел или позванный отказался.
    async fn group_left(&mut self, contact: ContactId, identity: [u8; 32]) {
        if !self.inner.devices().main {
            return;
        }
        let me = self.person;
        let PeerState::Group(g) = &mut self.state else { return };
        if g.admin != me || g.left {
            return;
        }
        if identity != me && g.members.iter().any(|m| m.identity == identity) {
            g.members.retain(|m| m.identity != identity);
            groups::rotate(g, now());
            if self.inner.store.lock().expect("store").put_group(g).is_err() {
                return;
            }
            broadcast(&self.inner, me, g, &[]);
            groups::group_changed(&self.inner, g);
            self.subscribe().await;
        } else if g.invited.iter().any(|(c, _)| *c == contact) {
            g.invited.retain(|(c, _)| *c != contact);
            let _ = self.inner.store.lock().expect("store").put_group(g);
            groups::group_changed(&self.inner, g);
        }
    }

    /// Новый состав от создателя.
    async fn group_state(&mut self, from: [u8; 32], st: &GroupState) {
        let me = self.person;
        let PeerState::Group(g) = &mut self.state else { return };
        if g.left || !groups::apply_state(g, &me, &from, st, now()) {
            return;
        }
        if self.inner.store.lock().expect("store").put_group(g).is_err() {
            return;
        }
        groups::group_changed(&self.inner, g);
        if g.left {
            self.stop = true;
            return;
        }
        self.reconnect = true;
        self.subscribe().await;
    }

    fn group_removed(&mut self, from: [u8; 32], version: u32) {
        let PeerState::Group(g) = &mut self.state else { return };
        if from != g.admin || version < g.version || g.left {
            return;
        }
        g.left = true;
        let _ = self.inner.store.lock().expect("store").put_group(g);
        groups::group_changed(&self.inner, g);
        self.stop = true;
    }

    /// Позвать контакт (только создатель).
    fn group_invite(&mut self, contact: ContactId) -> Result<()> {
        if !self.inner.devices().main {
            return Err(EngineError::NotMain);
        }
        let me = self.person;
        let PeerState::Group(g) = &mut self.state else { return Err(EngineError::UnknownContact) };
        if g.admin != me {
            return Err(EngineError::NotAdmin);
        }
        let peer = self.inner.store.lock().expect("store").contact(contact)?.ok_or(EngineError::UnknownContact)?;
        if g.member(&peer.peer).is_some() {
            return Ok(());
        }
        if !g.invited.iter().any(|(c, _)| *c == contact) {
            if groups::people(g) + g.invited.len() >= payload::MAX_MEMBERS {
                return Err(EngineError::GroupFull);
            }
            g.invited.push((contact, now()));
        }
        self.inner.store.lock().expect("store").put_group(g)?;
        self.inner.control(contact, payload::group_invite(&g.id.0, &g.name));
        groups::group_changed(&self.inner, g);
        Ok(())
    }

    /// Убрать участника (только создатель): новый секрет, ушедшему — «вас убрали».
    fn group_remove(&mut self, identity: [u8; 32]) -> Result<()> {
        if !self.inner.devices().main {
            return Err(EngineError::NotMain);
        }
        let me = self.person;
        let PeerState::Group(g) = &mut self.state else { return Err(EngineError::UnknownContact) };
        if g.admin != me {
            return Err(EngineError::NotAdmin);
        }
        if identity == me || g.member(&identity).is_none() {
            return Err(EngineError::UnknownContact);
        }
        g.members.retain(|m| m.identity != identity);
        groups::rotate(g, now());
        self.inner.store.lock().expect("store").put_group(g)?;
        broadcast(&self.inner, me, g, &[identity]);
        groups::group_changed(&self.inner, g);
        Ok(())
    }

    /// Выйти. Создатель, выходя, распускает группу.
    fn group_leave(&mut self) -> Result<()> {
        if !self.inner.devices().main {
            return Err(EngineError::NotMain);
        }
        let me = self.person;
        let PeerState::Group(g) = &mut self.state else { return Err(EngineError::UnknownContact) };
        if g.admin == me {
            let everyone: Vec<[u8; 32]> = g.members.iter().map(|m| m.identity).filter(|i| *i != me).collect();
            g.members.retain(|m| m.identity == me);
            g.version += 1;
            broadcast(&self.inner, me, g, &everyone);
            for (c, _) in std::mem::take(&mut g.invited) {
                self.inner.control(c, payload::group_removed(&g.id.0, g.version));
            }
        } else if let Some(via) = g.via {
            self.inner.control(via, payload::group_leave(&g.id.0));
        }
        g.left = true;
        self.inner.store.lock().expect("store").put_group(g)?;
        groups::group_changed(&self.inner, g);
        self.stop = true;
        Ok(())
    }

    /// Таймер переписки; ошибка — писать сюда нельзя (приглашение без ответа,
    /// группа, из которой я вышел).
    fn chat_timer(&self) -> Result<u32> {
        match &self.state {
            PeerState::Contact(c) => Ok(c.timer),
            // В группе пишу, когда мой ключ уже в составе (новое устройство ждёт создателя).
            PeerState::Group(g) if !g.left && g.version > 0 => {
                if g.members.iter().any(|m| m.receiver.session_id() == g.sender.session_id()) {
                    Ok(g.timer)
                } else {
                    Err(EngineError::NotReady)
                }
            }
            _ => Err(EngineError::UnknownContact),
        }
    }

    /// Шифрует для собеседника (Olm) или для группы (ключ отправителя).
    /// У контакта копия уходит и моим другим устройствам.
    fn seal(&mut self, body: &[u8], t: u64) -> Result<(Packet, Event)> {
        let me = self.me;
        let (packet, copy) = match &mut self.state {
            PeerState::Contact(c) => (device::seal_contact(c, &me, body, t)?, true),
            PeerState::Group(g) => (g.sender.encrypt(&g.secret, body, t)?, true),
            _ => return Err(EngineError::UnknownContact),
        };
        let event = envelope::wrap(&packet, t, self.inner.config.event_ttl.as_secs())?;
        if copy {
            self.inner.copy_to_own(self.id, &event.id.to_bytes(), t, body);
        }
        Ok((packet, event))
    }

    /// Стирает сообщение у себя и, если нужно, ставит в очередь команду собеседнику.
    /// `true` — команда в очереди.
    fn delete_message(&mut self, seq: i64, everyone: bool) -> Result<bool> {
        let erased = self.inner.store.lock().expect("store").delete_message(self.id, seq)?;
        let Some(erased) = erased else { return Ok(false) };
        self.waiting.retain(|o| o.seq != seq);
        if let Some(media) = &erased.message.media {
            self.incoming.remove(&media.id);
        }
        self.inner.emit(EngineEvent::Deleted { contact: self.id, seq });
        let m = &erased.message;
        // Собеседнику сообщать нечего: сообщение не уходило, оно не наше или
        // старой версии (без идентификатора события).
        if !m.outgoing || erased.never_sent || !(everyone || erased.parts_pending) {
            return Ok(false);
        }
        let Some(target) = m.event_id else { return Ok(false) };
        let me = self.me;
        let t = now();
        let body = payload::delete(&target, m.media.as_ref().map(|x| &x.id));
        let ttl = self.inner.config.event_ttl.as_secs();
        let event = match &mut self.state {
            PeerState::Contact(contact) => {
                let packet = device::seal_contact(contact, &me, &body, t)?;
                let event = envelope::wrap(&packet, t, ttl)?;
                self.inner.store.lock().expect("store").queue_control(contact, t, &event.as_json())?;
                event
            }
            // В группе — всем участникам, тем же ключом отправителя.
            PeerState::Group(g) => {
                let packet = g.sender.encrypt(&g.secret, &body, t)?;
                let _ = self.inner.store.lock().expect("store").put_group(g);
                let event = envelope::wrap(&packet, t, ttl)?;
                self.inner.store.lock().expect("store").queue_raw(self.id, t, &event.as_json())?;
                event
            }
            _ => return Ok(false),
        };
        self.inner.copy_to_own(self.id, &event.id.to_bytes(), t, &body);
        Ok(true)
    }

    /// Шифрует и ставит в очередь. Отправка — в `flush`. Если в чате включены
    /// исчезающие сообщения, срок уходит вместе с текстом: собеседник сотрёт своё
    /// через столько же после получения.
    fn send(&mut self, text: &str, quote: Option<i64>) -> Result<Message> {
        // На приглашение ещё не ответили или из группы вышли: писать некому.
        let ttl = self.chat_timer()?;
        let t = now();
        // Ответ: цитата из исходного (начало текста или имя файла).
        let reply = match quote {
            Some(seq) => {
                let m = self.inner.store.lock().expect("store").message(self.id, seq)?.ok_or(EngineError::UnknownContact)?;
                let event = m.event_id.ok_or(EngineError::CannotEdit)?;
                let source = if m.text.is_empty() { m.media.as_ref().map_or("", |x| x.name.as_str()) } else { m.text.as_str() };
                Some(Reply { event, mine: m.outgoing, quote: payload::clip(source, payload::MAX_QUOTE).to_string(), author: m.author })
            }
            None => None,
        };
        let body = match &reply {
            Some(r) => payload::reply(text, ttl, &r.event, r.mine, &r.quote),
            None => payload::text_ttl(text, ttl),
        };
        let (_, event) = self.seal(&body, t)?;
        let meta = MessageMeta { expires_at: expiry(t, ttl), event_id: Some(event.id.to_bytes()), reply, ..Default::default() };
        let chat = self.state.chat().ok_or(EngineError::UnknownContact)?;
        let msg = self.inner.store.lock().expect("store").record_outgoing_in(chat, t, text, &event.as_json(), meta)?;
        self.inner.note_expiry(msg.expires_at);
        self.inner.emit(EngineEvent::Message(msg.clone()));
        Ok(msg)
    }

    /// Поправить своё текстовое сообщение: новый текст у себя и команда собеседнику.
    fn edit(&mut self, seq: i64, text: &str) -> Result<Message> {
        self.chat_timer()?;
        let t = now();
        let m = self.inner.store.lock().expect("store").message(self.id, seq)?.ok_or(EngineError::CannotEdit)?;
        let fresh = t.saturating_sub(m.at) <= crate::EDIT_WINDOW;
        let Some(target) = m.event_id.filter(|_| m.outgoing && m.timer.is_none() && m.media.is_none() && fresh) else {
            return Err(EngineError::CannotEdit);
        };
        let (_, event) = self.seal(&payload::edit(&target, text), t)?;
        let chat = self.state.chat().ok_or(EngineError::UnknownContact)?;
        let msg = self.inner.store.lock().expect("store").edit_outgoing_in(chat, seq, text, t, &event.as_json())?;
        self.inner.emit(EngineEvent::Edited(msg.clone()));
        Ok(msg)
    }

    /// Моя реакция на сообщение (пустая — убрать): собеседнику или в группу и своим.
    fn react(&mut self, seq: i64, emoji: &str) -> Result<Message> {
        self.chat_timer()?;
        if !emoji.is_empty() && !payload::REACTIONS.contains(&emoji) {
            return Err(EngineError::CannotEdit);
        }
        let t = now();
        let m = self.inner.store.lock().expect("store").message(self.id, seq)?.ok_or(EngineError::CannotEdit)?;
        let Some(target) = m.event_id.filter(|_| m.timer.is_none()) else { return Err(EngineError::CannotEdit) };
        let body = payload::react(&target, emoji);
        let me = self.me;
        let ttl = self.inner.config.event_ttl.as_secs();
        let event = match &mut self.state {
            PeerState::Contact(contact) => {
                let packet = device::seal_contact(contact, &me, &body, t)?;
                let event = envelope::wrap(&packet, t, ttl)?;
                self.inner.store.lock().expect("store").queue_control(contact, t, &event.as_json())?;
                event
            }
            PeerState::Group(g) => {
                let packet = g.sender.encrypt(&g.secret, &body, t)?;
                let event = envelope::wrap(&packet, t, ttl)?;
                let mut store = self.inner.store.lock().expect("store");
                store.put_group(g)?;
                store.queue_raw(self.id, t, &event.as_json())?;
                event
            }
            _ => return Err(EngineError::UnknownContact),
        };
        self.inner.copy_to_own(self.id, &event.id.to_bytes(), t, &body);
        let person = self.person;
        let changed = self.inner.store.lock().expect("store").apply_reaction(self.id, &target, &person, true, emoji, None)?;
        let msg = match changed {
            Some(msg) => msg,
            None => m,
        };
        self.inner.emit(EngineEvent::Edited(msg.clone()));
        Ok(msg)
    }

    /// Фото или видео: описание с ключом файла — Olm-сообщением, сам файл — частями
    /// (media.rs). Всё шифруется и встаёт в очередь сразу; уходит по частям в `flush`.
    fn send_media(&mut self, draft: MediaDraft) -> Result<Message> {
        let ttl = self.chat_timer()?;
        let t = now();
        let mut id = [0u8; 16];
        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut id);
        OsRng.fill_bytes(key.as_mut());
        let info = MediaInfo {
            id,
            key: *key,
            kind: draft.kind,
            size: draft.data.len() as u32,
            width: draft.width,
            height: draft.height,
            duration_ms: draft.duration_ms,
            thumb: draft.thumb,
            name: draft.name,
        };
        let chunks = info.chunks();
        let event_ttl = self.inner.config.event_ttl.as_secs();
        let (packet, event) = self.seal(&payload::media(&info, &draft.caption, ttl), t)?;
        let mut parts = Vec::with_capacity(chunks as usize);
        for (i, data) in draft.data.chunks(MEDIA_CHUNK as usize).enumerate() {
            let sealed = media::seal(&key, &id, i as u32, chunks, data);
            let part = Packet { address: packet.address, body: media::body(&id, i as u32, &sealed) };
            parts.push((envelope::wrap(&part, t, event_ttl)?.as_json(), sealed));
        }
        let meta = MessageMeta { expires_at: expiry(t, ttl), media: Some(info), event_id: Some(event.id.to_bytes()), ..Default::default() };
        let msg = self.inner.store.lock().expect("store").record_outgoing_media_in(self.state.chat().ok_or(EngineError::UnknownContact)?, t, &draft.caption, &event.as_json(), &parts, meta)?;
        self.inner.note_expiry(msg.expires_at);
        self.inner.emit(EngineEvent::Message(msg.clone()));
        Ok(msg)
    }

    /// Меняет таймер исчезающих сообщений и сообщает об этом собеседнику.
    fn set_timer(&mut self, secs: u32) -> Result<Message> {
        match &self.state {
            PeerState::Contact(_) => {}
            // В группе таймер ставит создатель — он входит в состав.
            PeerState::Group(g) if g.admin == self.person && !g.left && self.inner.devices().main => {}
            PeerState::Group(_) => return Err(EngineError::NotAdmin),
            _ => return Err(EngineError::UnknownContact),
        }
        let t = now();
        let (_, event) = self.seal(&payload::timer(secs), t)?;
        match &mut self.state {
            PeerState::Contact(c) => c.timer = secs,
            PeerState::Group(g) => {
                g.timer = secs;
                g.version += 1;
            }
            _ => {}
        }
        // Отметка о смене таймера исчезает по новому таймеру.
        let meta = MessageMeta { expires_at: expiry(t, secs), timer: Some(secs), event_id: Some(event.id.to_bytes()), ..Default::default() };
        let chat = self.state.chat().ok_or(EngineError::UnknownContact)?;
        let msg = self.inner.store.lock().expect("store").record_outgoing_in(chat, t, "", &event.as_json(), meta)?;
        if let PeerState::Group(g) = &self.state {
            broadcast(&self.inner, self.person, g, &[]);
            groups::group_changed(&self.inner, g);
        }
        self.inner.note_expiry(msg.expires_at);
        self.inner.emit(EngineEvent::Message(msg.clone()));
        Ok(msg)
    }

    /// Подписка (или переподписка) на текущие адреса на всех релеях пула.
    async fn subscribe(&mut self) {
        if let Some(old) = self.sub.take() {
            self.pool.unsubscribe(&old.id).await;
        }
        let t = now();
        let addresses = self.listening(t);
        let id = SubscriptionId::generate();
        // Моё направление пары (части моих файлов с другого устройства) — на релеях собеседника.
        let read = if matches!(self.state, PeerState::Contact(_)) && self.inner.own_multi() {
            self.inner.targets(&self.state.all_relays())
        } else {
            self.inner.targets(self.state.read_relays())
        };
        self.pool.subscribe_on(&id, envelope::filter_for(&addresses, self.state.since()), &read).await;
        self.sub = Some(Sub { id, addresses, started: t });
    }

    /// Отправляет очередь. Неотправленное остаётся до следующей попытки.
    ///
    /// У фото и видео событий много: сообщение «отправлено», когда ушло последнее.
    /// Частей за заход уходит не больше [`PARTS_PER_FLUSH`]; если релеи перестали
    /// принимать части (например, ограничили частоту), остальные ждут следующего такта.
    async fn flush(&mut self) {
        if self.pool.is_empty() {
            return;
        }
        let queue = match self.inner.store.lock().expect("store").outbox(self.id) {
            Ok(q) => q,
            Err(_) => return,
        };
        self.left.clear();
        for item in &queue {
            *self.left.entry(item.seq).or_default() += 1;
        }
        self.failed.clear();
        // Сначала сообщения (текст, описания файлов, служебные команды) — по одному
        // и по порядку, чтобы собеседник получил их в том же порядке. Они не ждут,
        // пока догрузится файл, отправленный раньше.
        let (heads, parts): (Vec<Outgoing>, Vec<Outgoing>) = queue.into_iter().partition(|o| o.part == 0);
        let write = self.inner.targets(self.state.write_relays());
        for item in heads {
            let sent = if self.aged(&item) {
                Some(false)
            } else {
                match Event::from_json(&item.event_json) {
                    Ok(event) => {
                        let report = self.pool.publish_to(&event, &write).await;
                        self.note_report(&report.latency, &report.failed);
                        report.delivered().then_some(true)
                    }
                    Err(_) => Some(false),
                }
            };
            self.settle(&item, sent);
        }
        // Потом части файлов — окном: в пути всегда до WINDOW штук.
        self.waiting = parts.into_iter().filter(|o| !self.flying_ids.contains(&(o.seq, o.part))).collect();
        self.parts_paused = false;
        self.refill();
    }

    fn aged(&self, item: &Outgoing) -> bool {
        now().saturating_sub(item.at) > self.inner.config.outbox_max_age.as_secs()
            || self.failed.contains(&item.seq)
            || item.event_json.len() > MAX_EVENT_JSON
    }

    /// Оценки релеев по итогам отправки. Отказы засчитываем, только если
    /// кто-то другой событие принял: иначе, скорее всего, пропала сама сеть.
    fn note_report(&self, accepted: &[(String, Duration)], failed: &[(String, TransportError)]) {
        let t = now();
        let mut h = self.inner.health.lock().expect("health");
        for (relay, waited) in accepted {
            h.accepted(relay, *waited, t);
        }
        if !accepted.is_empty() {
            for (relay, _) in failed {
                h.rejected(relay, t);
            }
        }
    }

    /// Куда слать части: релеи собеседника, лучшие и живые — первыми.
    fn part_order(&self) -> Vec<String> {
        let write = self.inner.targets(self.state.write_relays());
        let h = self.inner.health.lock().expect("health");
        let ranked = h.rank(&write);
        let healthy: Vec<String> = ranked.iter().filter(|r| h.healthy(r)).cloned().collect();
        if healthy.is_empty() { ranked } else { healthy }
    }

    /// Подкладывает части в окно отправки.
    fn refill(&mut self) {
        let order = self.part_order();
        while !self.parts_paused && self.flying.len() < WINDOW && !self.pool.is_empty() {
            let Some(item) = self.waiting.pop_front() else { break };
            if self.aged(&item) {
                self.settle(&item, Some(false));
                continue;
            }
            // Повтор по просьбе (parts == 1) — на другой релей, чем в первый раз.
            let repeat = item.parts == 1;
            if !repeat && self.inner.config.lose_parts.contains(&(item.part - 1)) {
                self.settle(&item, Some(true));
                continue;
            }
            let Ok(event) = Event::from_json(&item.event_json) else {
                self.settle(&item, Some(false));
                continue;
            };
            let sending = self.pool.publish_ranked(&event, &order, item.part as usize + usize::from(repeat));
            self.flying_ids.insert((item.seq, item.part));
            self.flying.push(Box::pin(async move { (item, sending.await) }));
        }
    }

    /// Релей ответил на часть (или ни один её не принял).
    fn landed(&mut self, item: Outgoing, attempts: Vec<Attempt>) {
        let ok = attempts.last().is_some_and(|(_, r)| r.is_ok());
        let accepted: Vec<(String, Duration)> = attempts.iter().filter_map(|(u, r)| r.as_ref().ok().map(|d| (u.clone(), *d))).collect();
        let failed: Vec<(String, TransportError)> =
            attempts.into_iter().filter_map(|(u, r)| r.err().map(|e| (u, e))).collect();
        self.note_report(&accepted, &failed);
        self.flying_ids.remove(&(item.seq, item.part));
        if ok {
            self.settle(&item, Some(true));
        } else {
            // Остаётся в очереди; следующий заход (такт) попробует снова.
            self.parts_paused = true;
        }
        self.refill();
    }

    /// Итог одной записи очереди: `Some(true)` — ушло, `Some(false)` — брошено
    /// (старое или битое), `None` — релеи не приняли, попробуем позже.
    fn settle(&mut self, item: &Outgoing, sent: Option<bool>) {
        let Some(sent) = sent else { return };
        // Сообщение могли удалить, пока часть была в пути.
        let Some(n) = self.left.get_mut(&item.seq) else { return };
        *n = n.saturating_sub(1);
        let n = *n;
        let state = match (sent, self.failed.contains(&item.seq)) {
            (false, false) => Some(Delivery::Failed),
            (true, _) if n == 0 => Some(Delivery::Sent),
            _ => None,
        };
        if !sent {
            self.failed.insert(item.seq);
        }
        if self.inner.store.lock().expect("store").outbox_part_done(self.id, item.seq, item.part, state).is_ok() {
            if let Some(state) = state.filter(|_| item.seq >= 0) {
                self.inner.emit(EngineEvent::Delivery { contact: self.id, seq: item.seq, state });
            }
            if sent && item.parts > 1 {
                self.inner.emit(EngineEvent::Progress { contact: self.id, seq: item.seq, done: item.parts.saturating_sub(n), total: item.parts });
            }
        }
    }

    /// Пришла часть фото или видео.
    fn on_part(&mut self, id: [u8; 16], index: u32, sealed: &[u8]) {
        let store = self.inner.store.lock().expect("store");
        let Ok(owner) = store.media_owner(&id) else { return };
        let limit = match owner {
            Some(MediaOwner::Gone) => return,
            Some(MediaOwner::Message { contact, chunks, .. }) if contact == self.id => chunks,
            Some(MediaOwner::Message { .. }) => return,
            // Сообщение с описанием ещё в пути: часть ждёт его.
            None => MAX_CHUNKS,
        };
        if index >= limit || !store.put_part(self.id, &id, index, sealed).unwrap_or(false) {
            return;
        }
        if let Some(MediaOwner::Message { seq, chunks, .. }) = owner {
            let done = store.part_count(&id).unwrap_or(0);
            drop(store);
            if done >= chunks {
                self.incoming.remove(&id);
            } else if let Some(t) = self.incoming.get_mut(&id) {
                t.last = Instant::now();
                t.asks = 0;
            }
            self.inner.emit(EngineEvent::Progress { contact: self.id, seq, done, total: chunks });
        }
    }

    /// После перезапуска: какие входящие файлы этого чата недогружены.
    fn track_unfinished(&mut self) {
        let store = self.inner.store.lock().expect("store");
        let Ok(recent) = store.messages(self.id, None, 200) else { return };
        for m in recent {
            let Some(media) = m.media.filter(|_| !m.outgoing) else { continue };
            let chunks = media.chunks();
            if store.part_count(&media.id).unwrap_or(chunks) < chunks {
                self.incoming.insert(media.id, Track { seq: m.seq, chunks, last: Instant::now(), asks: 0 });
            }
        }
    }

    /// Части входящих файлов давно не приходят — просим недостающие. Отправитель
    /// пришлёт только те, что уже отправлял (ещё не ушедшие и так придут).
    fn ask_missing(&mut self) -> Result<bool> {
        let after = self.inner.config.repair_after;
        let due: Vec<[u8; 16]> = self
            .incoming
            .iter()
            .filter(|(_, t)| t.last.elapsed() >= after && t.asks < MAX_ASKS)
            .map(|(id, _)| *id)
            .collect();
        let me = self.me;
        if !matches!(self.state, PeerState::Contact(_) | PeerState::Group(_)) {
            return Ok(false);
        }
        let mut queued = false;
        for id in due {
            let track = self.incoming.get_mut(&id).expect("есть");
            let store = self.inner.store.lock().expect("store");
            let alive = matches!(store.media_owner(&id)?, Some(MediaOwner::Message { seq, .. }) if seq == track.seq);
            let missing = if alive { store.missing_parts(&id, track.chunks, payload::MAX_RESEND)? } else { Vec::new() };
            drop(store);
            if missing.is_empty() {
                self.incoming.remove(&id);
                continue;
            }
            track.asks += 1;
            track.last = Instant::now();
            let t = now();
            let ask = payload::resend(&id, &missing);
            let ttl = self.inner.config.event_ttl.as_secs();
            match &mut self.state {
                PeerState::Contact(contact) => {
                    let packet = device::seal_contact(contact, &me, &ask, t)?;
                    let event = envelope::wrap(&packet, t, ttl)?;
                    self.inner.store.lock().expect("store").queue_control(contact, t, &event.as_json())?;
                }
                // В группе просьбу видят все; отвечает только автор файла.
                PeerState::Group(g) => {
                    let packet = g.sender.encrypt(&g.secret, &ask, t)?;
                    let event = envelope::wrap(&packet, t, ttl)?;
                    let mut store = self.inner.store.lock().expect("store");
                    store.put_group(g)?;
                    store.queue_raw(self.id, t, &event.as_json())?;
                }
                _ => {}
            }
            queued = true;
        }
        Ok(queued)
    }

    /// Собеседник просит части нашего файла заново: ставим в очередь те, что уже
    /// уходили (а не ждут своей очереди). Сессия и отметка о событии — вместе.
    fn resend_parts(&mut self, command_event: &[u8; 32], media: &[u8; 16], parts: &[u32]) -> bool {
        let t = now();
        let address = match &self.state {
            PeerState::Contact(c) => c.conversation.sending_address(t),
            PeerState::Group(g) => g.secret.sending_address(t),
            _ => return false,
        };
        let mut store = self.inner.store.lock().expect("store");
        let mut items = Vec::new();
        let mut target = None;
        if let Ok(Some(MediaOwner::Message { contact: owner, seq, chunks })) = store.media_owner(media) {
            let ours = owner == self.id && store.message(owner, seq).ok().flatten().is_some_and(|m| m.outgoing);
            if ours {
                let queued: HashSet<u32> =
                    store.outbox(self.id).unwrap_or_default().into_iter().filter(|o| o.seq == seq).map(|o| o.part).collect();
                let ttl = self.inner.config.event_ttl.as_secs();
                let mut asked: Vec<u32> = parts.iter().copied().filter(|p| *p < chunks && !queued.contains(&(p + 1))).collect();
                asked.sort_unstable();
                asked.dedup();
                for index in asked {
                    let Ok(Some(sealed)) = store.part(media, index) else { continue };
                    let part = Packet { address, body: media::body(media, index, &sealed) };
                    if let Ok(event) = envelope::wrap(&part, t, ttl) {
                        items.push((index + 1, event.as_json()));
                    }
                }
                target = Some(seq);
            }
        }
        let seq = target.unwrap_or(0);
        let saved = match &self.state {
            PeerState::Contact(contact) => store.queue_resend(contact, command_event, seq, t, &items),
            _ => store.queue_group_resend(self.id, command_event, seq, t, &items),
        };
        saved.is_ok() && !items.is_empty()
    }

    /// Входящее событие. `false` — задаче пора завершиться (контакт удалён и т.п.).
    async fn on_event(&mut self, event: &Event) -> bool {
        let t = now();
        let Some(body) = self.listening(t).iter().find_map(|a| envelope::unwrap(event, a).ok()) else {
            return true;
        };
        let event_id = event.id.to_bytes();
        let store_seen = self.inner.store.lock().expect("store").is_seen(&event_id);
        if store_seen.unwrap_or(false) {
            return true;
        }
        if let Some((media_id, index, sealed)) = media::parse(&body) {
            if matches!(self.state, PeerState::Contact(_) | PeerState::Group(_)) {
                self.on_part(media_id, index, sealed);
            }
            return true;
        }
        match &mut self.state {
            PeerState::Contact(contact) => {
                let me = self.me;
                let known = contact.devices.len();
                let opened = device::open_contact(&self.inner, contact, &me, &body, t);
                // Новое устройство собеседника написало первым — списки перечитать.
                if contact.devices.len() != known {
                    self.inner.emit(EngineEvent::Resync);
                }
                // Служебное об устройствах собеседника.
                if let Some((from, notice)) = opened.as_ref().and_then(|(from, d)| device::decode_contact(d).map(|n| (*from, n))) {
                    let before = contact.devices.len();
                    let out = device::on_contact_device(&self.inner, contact, &me, from, notice, t);
                    {
                        let store = self.inner.store.lock().expect("store");
                        let _ = store.put_contact(contact);
                        let _ = store.mark_seen(&event_id);
                    }
                    if contact.devices.len() != before {
                        self.inner.emit(EngineEvent::Resync);
                    }
                    if out.resubscribe {
                        self.reconnect = true;
                        self.subscribe().await;
                    }
                    if out.flush {
                        self.flush().await;
                    }
                    return true;
                }
                let decrypted = opened.map(|(_, d)| d);
                let mut store = self.inner.store.lock().expect("store");
                let incoming = match decrypted.as_deref().and_then(payload::decode) {
                    Some(Payload::Text { text, ttl }) => Some((text, MessageMeta { expires_at: expiry(t, ttl), ..Default::default() })),
                    Some(Payload::Reply { text, ttl, event, mine, quote }) => {
                        // «Моё» у отправителя — чужое у меня, и наоборот.
                        let reply = Some(Reply { event, mine: !mine, quote, author: None });
                        Some((text, MessageMeta { expires_at: expiry(t, ttl), reply, ..Default::default() }))
                    }
                    Some(Payload::Edit { event: target, text }) => {
                        if let Ok(Some(msg)) = store.apply_remote_edit(contact, &event_id, &target, &text) {
                            drop(store);
                            self.inner.emit(EngineEvent::Edited(msg));
                        }
                        return true;
                    }
                    Some(Payload::React { event: target, emoji }) => {
                        let _ = store.put_contact(contact);
                        let who = contact.peer;
                        let changed = store.apply_reaction(contact.id, &target, &who, false, &emoji, Some(&event_id));
                        drop(store);
                        if let Ok(Some(msg)) = changed {
                            self.inner.emit(EngineEvent::Edited(msg));
                        }
                        return true;
                    }
                    Some(Payload::Timer(secs)) => {
                        contact.timer = secs;
                        Some((String::new(), MessageMeta { expires_at: expiry(t, secs), timer: Some(secs), ..Default::default() }))
                    }
                    Some(Payload::Media { info, caption, ttl }) => {
                        Some((caption, MessageMeta { expires_at: expiry(t, ttl), media: Some(info), ..Default::default() }))
                    }
                    Some(Payload::Delete { event: target, media }) => {
                        if let Ok(Some(seq)) = store.apply_remote_delete(contact, &event_id, &target, media.as_ref()) {
                            drop(store);
                            if let Some(id) = media {
                                self.incoming.remove(&id);
                            }
                            self.inner.emit(EngineEvent::Deleted { contact: self.id, seq });
                        }
                        return true;
                    }
                    Some(Payload::Resend { media, parts }) => {
                        drop(store);
                        if self.resend_parts(&event_id, &media, &parts) {
                            self.flush_later();
                        }
                        return true;
                    }
                    Some(Payload::Bridges(lines)) => {
                        let _ = store.put_contact(contact);
                        let _ = store.mark_seen(&event_id);
                        drop(store);
                        self.inner.take_friend_bridges(&lines);
                        return true;
                    }
                    Some(Payload::Relays(list)) => {
                        // Собеседник теперь читает здесь — туда и пишем.
                        contact.peer_relays = list;
                        let _ = store.put_contact(contact);
                        let _ = store.mark_seen(&event_id);
                        drop(store);
                        self.reconnect = true;
                        // Старый Опал собеседника пишет только главному — оно передаёт своим.
                        self.share_relays();
                        return true;
                    }
                    Some(
                        p @ (Payload::GroupInvite { .. }
                        | Payload::GroupJoin { .. }
                        | Payload::GroupLeave { .. }
                        | Payload::GroupState(_)
                        | Payload::GroupKeys { .. }
                        | Payload::GroupRemoved { .. }),
                    ) => {
                        let _ = store.put_contact(contact);
                        let _ = store.mark_seen(&event_id);
                        drop(store);
                        let from = contact.peer;
                        groups::on_control(&self.inner, self.id, from, p);
                        return true;
                    }
                    _ => None,
                };
                match incoming {
                    Some((text, meta)) => {
                        if let Ok(msg) = store.record_incoming_with(contact, &event_id, t, &text, meta) {
                            // Части могли прийти раньше описания.
                            let early = msg.media.as_ref().map(|m| (store.part_count(&m.id).unwrap_or(0), m.chunks()));
                            drop(store);
                            if let (Some(m), Some((done, total))) = (&msg.media, early) {
                                if done < total {
                                    self.incoming.insert(m.id, Track { seq: msg.seq, chunks: total, last: Instant::now(), asks: 0 });
                                }
                            }
                            self.inner.note_expiry(msg.expires_at);
                            let seq = msg.seq;
                            self.inner.emit(EngineEvent::Message(msg));
                            if let Some((done, total)) = early.filter(|(done, _)| *done > 0) {
                                self.inner.emit(EngineEvent::Progress { contact: self.id, seq, done, total });
                            }
                        }
                    }
                    // Незнакомый тип из будущей версии или мусор: сессию сохраняем, событие помечаем.
                    _ => {
                        let _ = store.put_contact(contact);
                        let _ = store.mark_seen(&event_id);
                    }
                }
            }
            PeerState::Group(g) => {
                // Своё (с этого или другого моего устройства) приходит копией по своему каналу.
                let me = self.person;
                // Внешний слой — текущим секретом или прежним (опоздавшие).
                let opened = std::iter::once(&g.secret)
                    .chain(g.previous.as_ref().map(|(s, _)| s))
                    .find_map(|s| opal_core::group::open(s, &body).ok());
                let decrypted = opened.and_then(|sealed| {
                    let m = g.member_by_session(&sealed.sender)?;
                    let author = m.identity;
                    let (data, index) = m.receiver.decrypt(&sealed).ok()?;
                    Some((author, groups::tag(&sealed.sender, index), data))
                });
                let mut store = self.inner.store.lock().expect("store");
                // Чужое, от бывшего участника, битое — или моё же, вернувшееся с релея.
                let Some((author, tag, data)) = decrypted.filter(|(a, _, _)| *a != me) else {
                    let _ = store.mark_seen(&event_id);
                    return true;
                };
                let base = MessageMeta { author: Some(author), ..Default::default() };
                let incoming = match payload::decode(&data) {
                    Some(Payload::Text { text, ttl }) => Some((text, MessageMeta { expires_at: expiry(t, ttl), ..base })),
                    Some(Payload::Reply { text, ttl, event, quote, .. }) => {
                        // Чьё процитированное — смотрим у себя: моё или чьё-то из группы.
                        let (mine, quoted) = match store.find_by_event(g.id, &event, true) {
                            Ok(Some(_)) => (true, None),
                            _ => (false, store.find_by_event(g.id, &event, false).ok().flatten().and_then(|m| m.author)),
                        };
                        let reply = Some(Reply { event, mine, quote, author: quoted });
                        Some((text, MessageMeta { expires_at: expiry(t, ttl), reply, ..base }))
                    }
                    Some(Payload::Edit { event: target, text }) => {
                        if let Ok(Some(msg)) = store.apply_group_edit(g, &event_id, &target, &author, &text) {
                            drop(store);
                            self.inner.emit(EngineEvent::Edited(msg));
                        }
                        return true;
                    }
                    Some(Payload::React { event: target, emoji }) => {
                        if let Ok(Some(msg)) = store.apply_reaction(g.id, &target, &author, false, &emoji, Some(&event_id)) {
                            drop(store);
                            self.inner.emit(EngineEvent::Edited(msg));
                        }
                        return true;
                    }
                    Some(Payload::Delete { event: target, media }) => {
                        if let Ok(Some(seq)) = store.apply_group_delete(g, &event_id, &target, &author, media.as_ref()) {
                            drop(store);
                            if let Some(id) = media {
                                self.incoming.remove(&id);
                            }
                            self.inner.emit(EngineEvent::Deleted { contact: self.id, seq });
                        }
                        return true;
                    }
                    Some(Payload::Resend { media, parts }) => {
                        drop(store);
                        if self.resend_parts(&event_id, &media, &parts) {
                            self.flush_later();
                        }
                        return true;
                    }
                    Some(Payload::Media { info, caption, ttl }) => {
                        Some((caption, MessageMeta { expires_at: expiry(t, ttl), media: Some(info), ..base }))
                    }
                    // Отметку о таймере принимаем только от создателя (сам таймер — в составе).
                    Some(Payload::Timer(secs)) if author == g.admin => {
                        Some((String::new(), MessageMeta { expires_at: expiry(t, secs), timer: Some(secs), ..base }))
                    }
                    _ => None,
                };
                let Some((text, meta)) = incoming else {
                    let _ = store.mark_seen(&event_id);
                    return true;
                };
                if let Ok(Some(msg)) = store.record_group_incoming(g, &event_id, &tag, t, &text, meta) {
                    let early = msg.media.as_ref().map(|m| (store.part_count(&m.id).unwrap_or(0), m.chunks()));
                    drop(store);
                    if let (Some(m), Some((done, total))) = (&msg.media, early) {
                        if done < total {
                            self.incoming.insert(m.id, Track { seq: msg.seq, chunks: total, last: Instant::now(), asks: 0 });
                        }
                    }
                    self.inner.note_expiry(msg.expires_at);
                    let seq = msg.seq;
                    self.inner.emit(EngineEvent::Message(msg));
                    if let Some((done, total)) = early.filter(|(done, _)| *done > 0) {
                        self.inner.emit(EngineEvent::Progress { contact: self.id, seq, done, total });
                    }
                }
            }
            PeerState::Own(own) => {
                let out = device::on_own_event(&self.inner, own, &body, &event_id, t);
                if out.resubscribe {
                    self.reconnect = true;
                    self.subscribe().await;
                }
                if out.flush {
                    self.flush().await;
                }
            }
            PeerState::Stub(stub) => {
                let me = self.me;
                match device::complete_stub(&self.inner, stub, &me, &body, t) {
                    Some((contact, _hello)) => {
                        {
                            let store = self.inner.store.lock().expect("store");
                            let _ = store.put_contact(&contact);
                            let _ = store.delete_contact_stub(self.id);
                            let _ = store.mark_seen(&event_id);
                        }
                        self.state = PeerState::Contact(Box::new(contact));
                        self.inner.emit(EngineEvent::ContactAdded { contact: self.id });
                        self.reconnect = true;
                        self.subscribe().await;
                    }
                    None => {
                        let _ = self.inner.store.lock().expect("store").mark_seen(&event_id);
                    }
                }
            }
            // Новое устройство: главное приняло ссылку привязки.
            PeerState::Pending(pending) if self.id == LINK_ID => {
                let done = self.inner.identity.lock().expect("identity").complete_invite(&pending.invite, &body, t);
                let _ = self.inner.store.lock().expect("store").mark_seen(&event_id);
                if let Ok((conversation, first)) = done {
                    if device::complete_link(&self.inner, conversation, &first, pending.relays.clone(), t).is_ok() {
                        self.inner.peers.lock().expect("peers").remove(&LINK_ID);
                        return false;
                    }
                }
            }
            PeerState::Pending(pending) => {
                let completed = {
                    let mut identity = self.inner.identity.lock().expect("identity");
                    match identity.complete_invite(&pending.invite, &body, t) {
                        Ok((conversation, first)) => {
                            let text = match payload::decode(&first) {
                                Some(Payload::Text { text, .. }) => text,
                                _ => String::new(),
                            };
                            let contact = Contact::new(self.id, pending.name.clone(), pending.relays.clone(), t, conversation);
                            let saved = self.inner.store.lock().expect("store").complete_pending(&contact, &identity, &event_id, t, &text);
                            saved.ok().map(|msg| (contact, msg))
                        }
                        Err(_) => {
                            // Чужой или повторный ответ на израсходованное приглашение.
                            let _ = self.inner.store.lock().expect("store").mark_seen(&event_id);
                            None
                        }
                    }
                };
                if let Some((contact, msg)) = completed {
                    self.state = PeerState::Contact(Box::new(contact));
                    self.inner.emit(EngineEvent::ContactAdded { contact: self.id });
                    self.inner.emit(EngineEvent::Message(msg));
                    device::on_new_contact(&self.inner, self.id);
                    // Дальше — адреса пары, которых в приглашении не было.
                    self.subscribe().await;
                    // Исчезающие по умолчанию ставит тот, кто приглашал: так у пары
                    // не бывает двух таймеров наперегонки. Собеседник увидит отметку.
                    let secs = self.inner.new_chat_timer();
                    if secs > 0 && self.set_timer(secs).is_ok() {
                        self.flush().await;
                    }
                }
            }
        }
        true
    }

    /// Релей отдал всё сохранённое: отмечаем, докуда догрузили.
    fn on_end_of_stored(&mut self, subscription: &SubscriptionId) {
        let Some(sub) = &self.sub else { return };
        if &sub.id != subscription {
            return;
        }
        match &mut self.state {
            PeerState::Contact(contact) if sub.started > contact.synced_until => {
                contact.synced_until = sub.started;
                let _ = self.inner.store.lock().expect("store").put_contact(contact);
            }
            PeerState::Group(g) if sub.started > g.synced_until => {
                g.synced_until = sub.started;
                let _ = self.inner.store.lock().expect("store").put_group(g);
            }
            PeerState::Own(o) if sub.started > o.synced_until => {
                o.synced_until = sub.started;
                let _ = self.inner.store.lock().expect("store").put_own_devices(o);
            }
            _ => {}
        }
    }

    /// Раз в `tick`: сменились ли адреса (новые сутки), не истекло ли приглашение,
    /// повторная отправка очереди.
    async fn on_tick(&mut self) -> bool {
        let t = now();
        if let PeerState::Pending(p) = &self.state {
            if p.invite.is_expired(t) {
                let _ = self.inner.store.lock().expect("store").delete_pending(self.id);
                self.inner.peers.lock().expect("peers").remove(&self.id);
                self.inner.emit(EngineEvent::InviteExpired { invite: self.id });
                return false;
            }
        }
        if let PeerState::Contact(c) = &mut self.state {
            // Прежний секрет пары отслужил.
            if c.previous.is_some_and(|(_, until)| until <= t) {
                c.previous = None;
                let _ = self.inner.store.lock().expect("store").put_contact(c);
            }
        }
        if let PeerState::Group(g) = &mut self.state {
            // Прежний секрет отслужил; неотвеченные приглашения забываем.
            let expired = g.previous.as_ref().is_some_and(|(_, until)| *until <= t);
            let before = g.invited.len();
            g.invited.retain(|(_, at)| t.saturating_sub(*at) < groups::INVITED_FOR);
            if expired || g.invited.len() != before {
                if expired {
                    g.previous = None;
                }
                let _ = self.inner.store.lock().expect("store").put_group(g);
            }
        }
        if !self.pool.is_empty() {
            if self.mend_due() && self.mend_relays() {
                self.reconnect = true;
                self.subscribe().await;
            }
            if self.cover_due() {
                self.queue_cover();
            }
            self.maybe_share_bridges();
            if self.sub.as_ref().is_some_and(|s| s.addresses != self.listening(t)) {
                self.subscribe().await;
            }
            let _ = self.ask_missing();
            self.flush().await;
        }
        self.inner.save_health();
        true
    }

    /// Отправить очередь не сразу, а через случайные 0…`reply_delay`.
    fn flush_later(&mut self) {
        let wait = random_upto(self.inner.config.reply_delay);
        let at = Instant::now() + wait;
        self.flush_at = Some(self.flush_at.map_or(at, |a| a.min(at)));
    }

    /// Пора ли пустышку. Промежутки случайные (как у потока Пуассона), так что по
    /// ним не угадать, где пустышка, а где сообщение.
    fn cover_due(&mut self) -> bool {
        let Some(every) = self.inner.config.cover_every else { return false };
        if !self.inner.cover_on.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        if !matches!(self.state, PeerState::Contact(_)) {
            return false;
        }
        let now = Instant::now();
        let next = || now + cover_wait(every, self.inner.config.tick);
        match self.cover_at {
            None => {
                self.cover_at = Some(next());
                false
            }
            Some(at) if now >= at => {
                self.cover_at = Some(next());
                true
            }
            Some(_) => false,
        }
    }

    /// Раз в несколько дней — мосты, которые помогают нам сейчас, собеседнику:
    /// вдруг у него Tor заблокирован, а его мосты уже не проходят.
    fn maybe_share_bridges(&mut self) {
        let every = self.inner.config.mend_every;
        if self.bridges_checked.is_some_and(|c| c.elapsed() < every) {
            return;
        }
        self.bridges_checked = Some(Instant::now());
        let me = self.me;
        let PeerState::Contact(contact) = &mut self.state else { return };
        if !self.inner.share_bridges_on() || !self.inner.bridges_share_due(self.id) {
            return;
        }
        let lines = self.inner.bridges_to_share();
        if lines.is_empty() {
            return;
        }
        let t = now();
        let Ok(packet) = device::seal_contact(contact, &me, &payload::bridges(&lines), t) else { return };
        let Ok(event) = envelope::wrap(&packet, t, self.inner.config.event_ttl.as_secs()) else { return };
        if self.inner.store.lock().expect("store").queue_control(contact, t, &event.as_json()).is_ok() {
            self.inner.bridges_shared(self.id);
        }
    }

    /// Пустышка в очередь: зашифрована той же сессией, тот же конверт и срок.
    fn queue_cover(&mut self) {
        let me = self.me;
        let PeerState::Contact(contact) = &mut self.state else { return };
        let t = now();
        let Ok(packet) = device::seal_contact(contact, &me, &payload::cover(OsRng.next_u64()), t) else { return };
        let Ok(event) = envelope::wrap(&packet, t, self.inner.config.event_ttl.as_secs()) else { return };
        let _ = self.inner.store.lock().expect("store").queue_control(contact, t, &event.as_json());
    }

    fn mend_due(&mut self) -> bool {
        let every = self.inner.config.mend_every;
        if self.mended.is_some_and(|m| m.elapsed() < every) {
            return false;
        }
        self.mended = Some(Instant::now());
        true
    }

    /// Чинит релеи, где я читаю: бросает мёртвые (один всегда остаётся) и, если
    /// живых меньше двух, добавляет лучший запасной. Изменилось — сообщает
    /// собеседнику новый список (он начнёт писать туда). `true` — список другой.
    fn mend_relays(&mut self) -> bool {
        // Чинит только главное и передаёт новый список своим устройствам.
        if !self.inner.devices().main {
            return false;
        }
        let me = self.me;
        let PeerState::Contact(contact) = &mut self.state else { return false };
        let t = now();
        let config = &self.inner.config;
        let after = config.relay_dead_after;
        let target = |r: &String| self.inner.target(r);
        let mut read = contact.relays.clone();
        {
            let h = self.inner.health.lock().expect("health");
            let dead = |r: &String| h.dead(&target(r), t, after);
            if read.iter().any(|r| !dead(r)) {
                read.retain(|r| !dead(r));
            }
            let alive = read.iter().filter(|r| !dead(r) && h.healthy(&target(r))).count();
            if alive < 2 && read.len() < payload::MAX_RELAYS {
                let spares: Vec<&String> = config
                    .relays
                    .iter()
                    .chain(config.spare_relays.iter())
                    .filter(|r| !read.contains(r) && !dead(r) && h.healthy(&target(r)))
                    .collect();
                let targets: Vec<String> = spares.iter().map(|r| target(r)).collect();
                if let Some(best) = h.rank(&targets).first() {
                    if let Some(i) = targets.iter().position(|t| t == best) {
                        read.push(spares[i].clone());
                    }
                }
            }
        }
        if read == contact.relays {
            return false;
        }
        contact.relays = read;
        let shared = device::ToOwn::Relays { chat: contact.id, relays: contact.relays.clone(), peer_relays: contact.peer_relays.clone() };
        self.inner.tell_own(&shared);
        // Сообщение «читаю здесь» — в очередь, как служебная команда.
        let Ok(packet) = device::seal_contact(contact, &me, &payload::relays(&contact.relays), t) else { return true };
        let Ok(event) = envelope::wrap(&packet, t, config.event_ttl.as_secs()) else { return true };
        let _ = self.inner.store.lock().expect("store").queue_control(contact, t, &event.as_json());
        true
    }
}

/// Когда стереть сообщение со сроком `ttl` секунд (0 — никогда).
pub(crate) fn expiry(t: u64, ttl: u32) -> u64 {
    if ttl == 0 {
        0
    } else {
        t.saturating_add(u64::from(ttl))
    }
}

/// Случайная пауза от нуля до `max`.
fn random_upto(max: Duration) -> Duration {
    let ms = max.as_millis() as u64;
    if ms == 0 {
        return Duration::ZERO;
    }
    Duration::from_millis(OsRng.next_u64() % (ms + 1))
}

/// Пауза до следующей пустышки: показательное распределение со средним `every`,
/// не короче такта и не длиннее четырёх средних.
fn cover_wait(every: Duration, tick: Duration) -> Duration {
    // Равномерное число в (0, 1]: из 53 случайных бит.
    let u = ((OsRng.next_u64() >> 11) + 1) as f64 / (1u64 << 53) as f64;
    let wait = every.mul_f64(-u.ln());
    wait.clamp(tick, every * 4)
}

/// Создатель раздаёт состав всем участникам (по перепискам пар), а `removed` —
/// «вас убрали». Участник, которого нет в моих контактах, состав не получит:
/// так быть не может — позвать можно только свой контакт.
fn broadcast(inner: &Inner, me: [u8; 32], g: &Group, removed: &[[u8; 32]]) {
    let state = payload::group_state(&groups::state_of(g));
    let mut sent: Vec<[u8; 32]> = Vec::new();
    for m in g.members.iter().filter(|m| m.identity != me) {
        if sent.contains(&m.identity) {
            continue;
        }
        sent.push(m.identity);
        if let Some(c) = inner.contact_by_identity(&m.identity) {
            inner.control(c, state.clone());
        }
    }
    for r in removed {
        if let Some(c) = inner.contact_by_identity(r) {
            inner.control(c, payload::group_removed(&g.id.0, g.version));
        }
    }
}
