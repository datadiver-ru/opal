//! Движок Опала — всё, с чем говорит интерфейс.
//!
//! Интерфейс (Flutter) ничего не знает о Tor, релеях и шифровании. Он вызывает
//! «создай приглашение», «прими приглашение», «отправь», «покажи переписку» и
//! слушает события движка. Всё остальное — здесь:
//!
//! - запуск Tor по лестнице путей; сработавший путь запоминается в хранилище;
//! - **у каждого контакта своя задача, своя цепочка Tor и свои соединения** с
//!   релеями: релей не может увидеть, что два контакта слушает один и тот же клиент;
//! - переподключение с нарастающей паузой, догрузка пропущенного после перезапуска;
//! - очередь отправки: сообщение сохраняется до отправки и уходит, когда появится
//!   связь, тем же самым событием (у получателя дублей не будет);
//! - смена адресов раз в сутки — переподписка без участия интерфейса;
//! - группы: общий адрес, ключ отправителя у каждого, состав — от создателя (group.rs).

mod device;
mod error;
mod group;
mod health;
mod media;
mod net;
mod payload;
mod peer;
mod safety;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use opal_core::{Identity, Invite};
use opal_store::{Contact, MessageMeta, PendingRecord, Store};
use opal_transport::envelope;
use opal_transport::{BridgeKind, PluggableTransports, PtProcesses, Route, Tor, TorDirs, TorOptions};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

pub use crate::device::{DeviceEntry, DevicesInfo};
pub use crate::error::{EngineError, Result};
pub use crate::group::{GroupInfo, GroupInviteInfo, MemberInfo};
pub use crate::safety::safety_code;
pub use opal_store::{ContactId, Delivery, MediaInfo, MediaKind, Message, Reaction};
pub use payload::REACTIONS;
pub use zeroize::Zeroizing;

/// Варианты таймера исчезающих сообщений, секунды (0 — выключено).
pub const TIMERS: [u32; 7] = [0, 5 * 60, 60 * 60, 8 * 60 * 60, 24 * 60 * 60, 7 * 24 * 60 * 60, 30 * 24 * 60 * 60];

use crate::net::Net;
use crate::peer::{Cmd, PeerState};

/// Настройка, в которой хранится последний сработавший путь в Tor.
const ROUTE_SETTING: &str = "tor_route";
/// Свои мосты пользователя (строки через перевод строки). В зашифрованной базе:
/// адрес непубличного моста — секрет, по нему мост можно заблокировать.
const BRIDGES_SETTING: &str = "custom_bridges";
/// Мосты, которые Опал сам получил от Tor Project (transport/src/moat.rs), и когда.
const AUTO_BRIDGES_SETTING: &str = "auto_bridges";
const AUTO_BRIDGES_AT: &str = "auto_bridges_at";
/// Страна для мостов, выбранная вручную (иначе — из настроек устройства).
const COUNTRY_SETTING: &str = "bridge_country";
/// Как часто обновлять полученные мосты: заблокированные сменятся свежими.
const AUTO_BRIDGES_EVERY: u64 = 3 * 24 * 60 * 60;
/// Здоровье релеев (health.rs): кто отвечает, кто нет.
const HEALTH_SETTING: &str = "relay_health";
/// Таймер исчезающих сообщений для новых чатов (u32 BE, секунды).
const NEW_CHAT_TIMER_SETTING: &str = "new_chat_timer";
/// Маскировочный трафик: 1 — включён, 0 — выключен.
const COVER_SETTING: &str = "cover";
/// До какого сообщения переписка прочитана: «read:<id контакта>» → i64 BE.
const READ_SETTING: &str = "read:";
/// Больше непрочитанных не считаем («99+» в интерфейсе).
const UNREAD_CAP: usize = 100;
/// Мосты, которые прислали контакты (строки через перевод строки, новые первыми).
const FRIEND_BRIDGES_SETTING: &str = "friend_bridges";
/// Обмениваться мостами с контактами: 1 — да (по умолчанию), 0 — нет.
const SHARE_BRIDGES_SETTING: &str = "share_bridges";
/// Когда контакту последний раз отправляли мосты: «bridges_sent:<id>» → секунды.
const BRIDGES_SENT_SETTING: &str = "bridges_sent:";
/// Больше мостов от контактов не храним.
const MAX_FRIEND_BRIDGES: usize = 12;
/// Без звука и уведомлений: «mute:<id контакта>» → 1.
const MUTE_SETTING: &str = "mute:";
/// Своё сообщение можно поправить в течение суток.
pub const EDIT_WINDOW: u64 = 24 * 60 * 60;
/// Больше найденного за раз не показываем.
const SEARCH_LIMIT: usize = 200;

/// Страны, где Tor блокируют или сильно мешают ему (по данным Tor Project и OONI).
/// Там Опал с первого запуска идёт через мосты, не пробуя Tor напрямую: эта
/// попытка долгая и хорошо заметна оборудованию цензора.
const CENSORED: &[&str] = &[
    "ru", "by", "kz", "uz", "tm", "cn", "ir", "mm", "vn", "eg", "sa", "ae", "pk", "tr", "sy", "et", "er", "ug", "kp", "cu", "ve",
];

/// Блокируют ли Tor в стране `country` (две буквы).
pub fn tor_censored(country: &str) -> bool {
    CENSORED.contains(&country.to_ascii_lowercase().as_str())
}
/// Предельная длина текста (байт UTF-8): с запасом под самую большую корзину дополнения.
pub const MAX_TEXT: usize = 32 * 1024;

/// Сколько чатов можно закрепить.
pub const MAX_PINNED: usize = 5;
const PINNED: &str = "pinned";
/// Предельный размер фото или видео.
pub const MAX_MEDIA: usize = 20 * 1024 * 1024;
/// Подпись и миниатюра едут в одном Olm-сообщении с ключом файла — они должны в него влезть.
const MAX_CAPTION: usize = 4 * 1024;
const MAX_THUMB: usize = 40 * 1024;

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Как выходить в сеть.
#[derive(Clone)]
pub enum NetworkMode {
    /// Через встроенный Tor (по умолчанию). `transports` — программы мостов, если есть.
    Tor { dirs: TorDirs, transports: Option<PluggableTransports> },
    /// Напрямую, без Tor. **Только по явному согласию пользователя**, с предупреждением
    /// «сообщения зашифрованы, но релей увидит ваш IP». Сам движок сюда не переходит.
    DirectWithConsent,
}

#[derive(Clone)]
pub struct EngineConfig {
    pub network: NetworkMode,
    /// Релеи для новых приглашений.
    pub relays: Vec<String>,
    /// Запасные релеи: ими пара чинится, если свои перестали отвечать.
    pub spare_relays: Vec<String>,
    /// Релей, который отвечал раньше, но столько времени подряд не отвечает, пара бросает.
    pub relay_dead_after: Duration,
    /// Как часто задача контакта проверяет здоровье своих релеев.
    pub mend_every: Duration,
    /// Часть релеев пары на связи, часть нет: как часто пробовать недостающие.
    pub relay_retry: Duration,
    /// Срок жизни приглашения.
    pub invite_ttl: Duration,
    /// Сколько релей хранит пакет (NIP-40).
    pub event_ttl: Duration,
    /// Сколько пытаться отправить сообщение, прежде чем пометить «не удалось».
    pub outbox_max_age: Duration,
    /// Пауза перед переподключением: от `reconnect_min`, удваивается до `reconnect_max`.
    pub reconnect_min: Duration,
    pub reconnect_max: Duration,
    /// Как часто задача контакта проверяет смену адресов, очередь и потерянные релеи.
    pub tick: Duration,
    /// Часть входящего файла не пришла так долго — просим её заново.
    pub repair_after: Duration,
    /// Маскировка: пустышки собеседнику в случайные моменты, в среднем раз в
    /// столько времени (пока есть связь). Релей не видит, когда пара на самом деле
    /// переписывается и сколько. `None` — выключено.
    pub cover_every: Option<Duration>,
    /// Ответы, которые движок шлёт сам (части файла по просьбе собеседника),
    /// уходят со случайной задержкой до стольких секунд: не сразу за входящим.
    pub reply_delay: Duration,
    /// Исчезающие сообщения в новом чате, пока пользователь не выбрал своё
    /// (настройка в хранилище главнее). Ставит тот, кто приглашал.
    pub new_chat_timer: u32,
    /// Как часто делиться с контактом мостами, которые помогают (если помогают).
    pub share_bridges_every: Duration,
    /// Как назвать это устройство в списке устройств («Телефон», «Ноутбук»).
    pub device_name: String,
    /// Только для тестов: считать, что Опал подключён этим путём.
    #[doc(hidden)]
    pub pretend_route: Option<Route>,
    /// Страна устройства (две буквы, по SIM или настройкам системы) — для мостов.
    pub country: Option<String>,
    /// Только для тестов: все соединения идут на этот адрес вместо адресов из приглашений.
    #[doc(hidden)]
    pub connect_override: Option<String>,
    /// Только для тестов: имя релея → настоящий адрес (точечная замена).
    #[doc(hidden)]
    pub relay_map: Vec<(String, String)>,
    /// Только для тестов: эти части файлов «теряются» при первой отправке.
    #[doc(hidden)]
    pub lose_parts: Vec<u32>,
}

impl EngineConfig {
    pub fn new(network: NetworkMode) -> Self {
        Self {
            network,
            relays: vec!["wss://relay.primal.net".into(), "wss://nos.lol".into()],
            spare_relays: vec![
                "wss://nostr.mom".into(),
                "wss://offchain.pub".into(),
                "wss://relay.nostr.bg".into(),
            ],
            relay_dead_after: Duration::from_secs(3 * 24 * 60 * 60),
            mend_every: Duration::from_secs(10 * 60),
            cover_every: Some(Duration::from_secs(30 * 60)),
            reply_delay: Duration::from_secs(8),
            new_chat_timer: 7 * 24 * 60 * 60,
            share_bridges_every: Duration::from_secs(3 * 24 * 60 * 60),
            device_name: String::new(),
            pretend_route: None,
            relay_retry: Duration::from_secs(60),
            invite_ttl: Duration::from_secs(24 * 60 * 60),
            event_ttl: Duration::from_secs(envelope::DEFAULT_TTL_SECS),
            outbox_max_age: Duration::from_secs(7 * 24 * 60 * 60),
            reconnect_min: Duration::from_secs(5),
            reconnect_max: Duration::from_secs(5 * 60),
            tick: Duration::from_secs(30),
            repair_after: Duration::from_secs(120),
            country: None,
            connect_override: None,
            relay_map: Vec::new(),
            lose_parts: Vec::new(),
        }
    }
}

/// Состояние связи — для «игры цвета» в интерфейсе (раздел 15.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetStatus {
    Starting,
    /// Пробуем путь в Tor: «Tor напрямую», «obfs4», …
    Trying(String),
    /// Тем же путём, готово N процентов.
    Progress(String, u8),
    /// В сети. Внутри — каким путём.
    Online(String),
    /// Tor не запустился ни одним путём; движок попробует ещё раз сам.
    Offline(String),
}

/// События для интерфейса.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    Network(NetStatus),
    /// Пришёл ответ на приглашение — появился контакт.
    ContactAdded { contact: ContactId },
    /// Приглашение истекло без ответа.
    InviteExpired { invite: ContactId },
    /// Новое сообщение (входящее или только что написанное исходящее).
    Message(Message),
    /// Изменилось состояние исходящего.
    Delivery { contact: ContactId, seq: i64, state: Delivery },
    /// Связь контакта с релеем появилась или пропала.
    Relay { contact: ContactId, relay: String, connected: bool },
    /// Исчезающие сообщения стёрты.
    Expired { contact: ContactId, seqs: Vec<i64> },
    /// Фото или видео: сколько уже отправлено или получено (`done` из `total`).
    Progress { contact: ContactId, seq: i64, done: u32, total: u32 },
    /// Сообщение удалено — вами или собеседником («удалить у всех»).
    Deleted { contact: ContactId, seq: i64 },
    /// Текст сообщения поправлен — вами или собеседником.
    Edited(Message),
    /// Меня позвали в группу.
    GroupInvited { group: ContactId },
    /// Группа изменилась: состав, название, я вступил, вышел или меня убрали.
    GroupChanged { group: ContactId },
    /// Мои устройства: привязали, отвязали, новое прислало имя.
    DevicesChanged,
    /// Изменились списки (другое моё устройство удалило чат, выключило звук…).
    Resync,
}

/// Фото или видео к отправке — уже без метаданных (opal-media).
pub struct MediaDraft {
    pub kind: MediaKind,
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
    /// Миниатюра JPEG.
    pub thumb: Vec<u8>,
    pub caption: String,
    /// Имя файла (только у [`MediaKind::File`]).
    pub name: String,
}

/// Мосты, полученные от Tor Project. Сами строки наружу не отдаются: их адреса — секрет.
#[derive(Debug, Clone, Default)]
pub struct AutoBridges {
    pub webtunnel: usize,
    pub obfs4: usize,
    /// Когда получены (0 — ещё ни разу).
    pub at: u64,
    /// Страна устройства и выбранная вручную (она главнее).
    pub country_device: Option<String>,
    pub country_chosen: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ContactInfo {
    pub id: ContactId,
    pub name: String,
    pub added_at: u64,
    /// Код для сверки при встрече (60 цифр).
    pub safety_code: String,
    /// Таймер исчезающих сообщений, секунды (0 — выключен).
    pub timer: u32,
    /// Непрочитанных входящих (не больше 100).
    pub unread: u32,
    /// Без звука и уведомлений.
    pub muted: bool,
    /// Сколько устройств собеседника я знаю.
    pub devices: u32,
    /// Контакт пришёл с главного устройства: ждём, пока собеседник отзовётся сюда.
    pub waiting: bool,
}

#[derive(Debug, Clone)]
pub struct InviteInfo {
    /// Под этим идентификатором появится контакт.
    pub id: ContactId,
    pub name: String,
    /// Ссылка для QR-кода: `opal://invite#opal1…`.
    pub link: String,
    pub expires_at: u64,
}

pub(crate) struct PeerHandle {
    cmds: mpsc::Sender<Cmd>,
    task: JoinHandle<()>,
}

pub(crate) struct Inner {
    pub store: Mutex<Store>,
    pub identity: Mutex<Identity>,
    pub config: EngineConfig,
    pub events: broadcast::Sender<EngineEvent>,
    pub net: watch::Sender<Option<Net>>,
    pub peers: Mutex<HashMap<ContactId, PeerHandle>>,
    pub status: Mutex<NetStatus>,
    /// Когда истекает ближайшее исчезающее сообщение (будит задачу стирания).
    pub expiry: watch::Sender<Option<u64>>,
    /// Здоровье релеев (общее для всех контактов).
    pub health: Mutex<health::Health>,
    /// Маскировочный трафик включён (меняется на ходу).
    pub cover_on: AtomicBool,
    /// Мои устройства (device.rs).
    pub devices: Mutex<device::Devices>,
}

impl Inner {
    pub fn emit(&self, e: EngineEvent) {
        if let EngineEvent::Network(s) = &e {
            *self.status.lock().expect("status") = s.clone();
        }
        let _ = self.events.send(e);
    }

    /// Новое сообщение со сроком: задача стирания проснётся не позже него.
    pub fn note_expiry(&self, at: u64) {
        if at == 0 {
            return;
        }
        self.expiry.send_if_modified(|next| match *next {
            Some(n) if n <= at => false,
            _ => {
                *next = Some(at);
                true
            }
        });
    }

    /// Ждёт, пока появится сеть. `None` — движок останавливается.
    pub async fn wait_net(&self) -> Option<Net> {
        let mut rx = self.net.subscribe();
        let net = rx.wait_for(|n| n.is_some()).await.ok()?;
        net.clone()
    }

    /// Куда подключаться на самом деле (в тестах — на тестовый релей).
    pub fn targets(&self, relays: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in relays {
            let t = self.target(r);
            if !out.contains(&t) {
                out.push(t);
            }
        }
        out
    }

    /// Настоящий адрес релея `relay` (в тестах — подменённый).
    pub fn target(&self, relay: &str) -> String {
        if let Some(url) = &self.config.connect_override {
            return url.clone();
        }
        self.config.relay_map.iter().find(|(from, _)| from == relay).map_or_else(|| relay.to_string(), |(_, to)| to.clone())
    }

    /// Таймер для нового чата: выбранный пользователем или из настроек движка.
    pub fn new_chat_timer(&self) -> u32 {
        let saved = self.store.lock().expect("store").setting(NEW_CHAT_TIMER_SETTING).ok().flatten();
        saved
            .and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok())
            .map(u32::from_be_bytes)
            .filter(|s| TIMERS.contains(s))
            .unwrap_or(self.config.new_chat_timer)
    }

    /// Обмен мостами с контактами включён.
    pub fn share_bridges_on(&self) -> bool {
        setting_text(self, SHARE_BRIDGES_SETTING).is_none_or(|v| v != "0")
    }

    /// Мосты, которыми стоит поделиться с контактами: только публичные (от Tor
    /// Project и от других контактов — свои мосты пользователя бывают частными)
    /// и только того вида, через который Опал сейчас действительно подключён.
    /// Встроенными делиться незачем: они есть у всех.
    pub fn bridges_to_share(&self) -> Vec<String> {
        let route = self.config.pretend_route.or_else(|| match &*self.net.borrow() {
            Some(Net::Tor(t)) => Some(t.route()),
            _ => None,
        });
        let Some(Route::Bridge(kind @ (BridgeKind::WebTunnel | BridgeKind::Obfs4))) = route else { return Vec::new() };
        let own = own_bridges(self);
        let mut out: Vec<String> = Vec::new();
        for line in setting_lines(self, AUTO_BRIDGES_SETTING).into_iter().chain(setting_lines(self, FRIEND_BRIDGES_SETTING)) {
            if PluggableTransports::kind_of(&line) == Some(kind) && !own.contains(&line) && !out.contains(&line) {
                out.push(line);
            }
        }
        out.truncate(payload::MAX_SHARED_BRIDGES);
        out
    }

    /// Мосты от контакта: проверяем каждую строку, берём только WebTunnel и obfs4,
    /// новые — в начало, всего не больше [`MAX_FRIEND_BRIDGES`]. Встают в лестницу
    /// последними: тот, кто держит мост, видит IP подключившегося.
    pub fn take_friend_bridges(&self, lines: &[String]) {
        if !self.share_bridges_on() {
            return;
        }
        let known: Vec<String> = own_bridges(self).into_iter().chain(setting_lines(self, AUTO_BRIDGES_SETTING)).collect();
        let mut fresh: Vec<String> = lines
            .iter()
            .filter_map(|l| PluggableTransports::parse_bridges([l]).ok()?.pop())
            .filter(|l| matches!(PluggableTransports::kind_of(l), Some(BridgeKind::WebTunnel | BridgeKind::Obfs4)))
            .filter(|l| !known.contains(l))
            .collect();
        if fresh.is_empty() {
            return;
        }
        for old in setting_lines(self, FRIEND_BRIDGES_SETTING) {
            if !fresh.contains(&old) {
                fresh.push(old);
            }
        }
        fresh.truncate(MAX_FRIEND_BRIDGES);
        let _ = self.store.lock().expect("store").set_setting(FRIEND_BRIDGES_SETTING, fresh.join("\n").as_bytes());
    }

    /// Пора ли поделиться мостами с контактом (и отметка «поделились» на сейчас).
    pub fn bridges_share_due(&self, contact: ContactId) -> bool {
        let key = format!("{BRIDGES_SENT_SETTING}{}", contact.to_hex());
        let last = setting_u64(self, &key);
        let t = now();
        if last != 0 && t.saturating_sub(last) < self.config.share_bridges_every.as_secs() {
            return false;
        }
        true
    }

    pub fn bridges_shared(&self, contact: ContactId) {
        let key = format!("{BRIDGES_SENT_SETTING}{}", contact.to_hex());
        let _ = self.store.lock().expect("store").set_setting(&key, now().to_string().as_bytes());
    }

    /// Сохраняет оценки релеев, если они менялись.
    pub fn save_health(&self) {
        let text = {
            let mut h = self.health.lock().expect("health");
            if !h.take_dirty() {
                return;
            }
            h.encode()
        };
        let _ = self.store.lock().expect("store").set_setting(HEALTH_SETTING, text.as_bytes());
    }

    /// Релеи для нового приглашения: свои по умолчанию (кроме мёртвых) и лучший
    /// проверенный запасной — чтобы у пары с самого начала было три пути.
    pub fn invite_relays(&self) -> Vec<String> {
        let t = now();
        let h = self.health.lock().expect("health");
        let after = self.config.relay_dead_after;
        let mut list: Vec<String> = self.config.relays.iter().filter(|r| !h.dead(&self.target(r), t, after)).cloned().collect();
        if list.is_empty() {
            list = self.config.relays.clone();
        }
        let spares: Vec<String> = self.config.spare_relays.iter().filter(|r| !list.contains(r)).cloned().collect();
        let targets: Vec<String> = spares.iter().map(|r| self.target(r)).collect();
        let best = h.rank(&targets).into_iter().find(|t| h.healthy(t) && h.score(t) >= 0.9);
        if let Some(best) = best {
            if let Some(i) = targets.iter().position(|t| *t == best) {
                list.push(spares[i].clone());
            }
        }
        list.truncate(payload::MAX_RELAYS);
        list
    }
}

pub struct Engine {
    inner: Arc<Inner>,
    net_task: Mutex<Option<JoinHandle<()>>>,
    expiry_task: Mutex<Option<JoinHandle<()>>>,
}

impl Engine {
    /// Запускает движок поверх открытого хранилища. Возвращается сразу: Tor и
    /// соединения поднимаются в фоне, о ходе дел сообщают события.
    pub async fn start(store: Store, config: EngineConfig) -> Result<Self> {
        let identity = match store.load_identity()? {
            Some(id) => id,
            None => {
                let id = Identity::generate();
                store.save_identity(&id)?;
                id
            }
        };
        let last_route = store
            .setting(ROUTE_SETTING)?
            .and_then(|v| std::str::from_utf8(&v).ok().and_then(Route::from_id));
        let pending = store.pending_invites()?;
        let contacts = store.contacts()?;
        let groups = store.groups()?;
        let own = store.own_devices()?;
        let stubs = store.contact_stubs()?;
        let devices = device::Devices::of(own.as_ref(), identity.identity_key());
        let health = store
            .setting(HEALTH_SETTING)?
            .map(|v| health::Health::decode(&String::from_utf8_lossy(&v)))
            .unwrap_or_default();
        let cover_on = store.setting(COVER_SETTING)?.is_none_or(|v| v.first() != Some(&0));

        let (events, _) = broadcast::channel(512);
        let (net, _) = watch::channel(None);
        let inner = Arc::new(Inner {
            store: Mutex::new(store),
            identity: Mutex::new(identity),
            config,
            events,
            net,
            peers: Mutex::new(HashMap::new()),
            status: Mutex::new(NetStatus::Starting),
            expiry: watch::channel(None).0,
            health: Mutex::new(health),
            cover_on: AtomicBool::new(cover_on),
            devices: Mutex::new(devices),
        });

        let net_task = tokio::spawn(run_network(inner.clone(), last_route));
        let expiry_task = tokio::spawn(run_expiry(inner.clone()));

        let t = now();
        for p in pending {
            if p.invite.is_expired(t) {
                inner.store.lock().expect("store").delete_pending(p.id)?;
                continue;
            }
            spawn_peer(&inner, p.id, PeerState::Pending(p));
        }
        for c in contacts {
            spawn_peer(&inner, c.id, PeerState::Contact(Box::new(c)));
        }
        // Группы, где я участник (не жду состав и не вышел).
        for g in groups.into_iter().filter(|g| g.version > 0 && !g.left) {
            spawn_peer(&inner, g.id, PeerState::Group(Box::new(g)));
        }
        if let Some(o) = own.filter(|o| !o.removed) {
            spawn_peer(&inner, device::OWN_ID, PeerState::Own(Box::new(o)));
        }
        for s in stubs {
            spawn_peer(&inner, s.id, PeerState::Stub(Box::new(s)));
        }
        Ok(Self { inner, net_task: Mutex::new(Some(net_task)), expiry_task: Mutex::new(Some(expiry_task)) })
    }

    /// События движка. Каждый подписчик получает все события с момента подписки.
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.inner.events.subscribe()
    }

    pub fn status(&self) -> NetStatus {
        self.inner.status.lock().expect("status").clone()
    }

    /// Свой ключ личности (для отображения отпечатка).
    pub fn identity_key(&self) -> [u8; 32] {
        self.inner.identity.lock().expect("identity").identity_key()
    }

    pub fn contacts(&self) -> Result<Vec<ContactInfo>> {
        // Код безопасности — от ключа человека (главного устройства), одинаковый на всех моих.
        let own = self.inner.devices().person;
        let store = self.inner.store.lock().expect("store");
        let contacts = store.contacts()?;
        let mut out = Vec::with_capacity(contacts.len());
        for c in contacts {
            let unread = unread_in(&store, c.id)?;
            let muted = store.setting(&mute_key(c.id))?.is_some_and(|v| v.first() == Some(&1));
            out.push(ContactInfo {
                id: c.id,
                name: c.name,
                added_at: c.added_at,
                safety_code: safety_code(&own, &c.peer),
                timer: c.timer,
                unread,
                muted,
                devices: 1 + c.devices.len() as u32,
                waiting: false,
            });
        }
        for s in store.contact_stubs()? {
            let unread = unread_in(&store, s.id)?;
            let muted = store.setting(&mute_key(s.id))?.is_some_and(|v| v.first() == Some(&1));
            out.push(ContactInfo {
                id: s.id,
                name: s.name,
                added_at: s.added_at,
                safety_code: safety_code(&own, &s.peer),
                timer: s.timer,
                unread,
                muted,
                devices: 0,
                waiting: true,
            });
        }
        Ok(out)
    }

    /// Закреплённые чаты, по порядку закрепления. На каждом устройстве свои.
    pub fn pinned(&self) -> Result<Vec<ContactId>> {
        let raw = self.inner.store.lock().expect("store").setting(PINNED)?;
        Ok(raw.map(|v| v.chunks_exact(16).filter_map(|c| c.try_into().ok().map(ContactId)).collect()).unwrap_or_default())
    }

    /// Закрепить чат наверху списка (или открепить). Не больше [`MAX_PINNED`].
    pub fn set_pinned(&self, chat: ContactId, on: bool) -> Result<()> {
        let mut list = self.pinned()?;
        // Удалённые чаты места не занимают.
        {
            let store = self.inner.store.lock().expect("store");
            let stubs = store.contact_stubs()?;
            list.retain(|c| {
                *c != chat
                    && (store.contact(*c).ok().flatten().is_some()
                        || store.group(*c).ok().flatten().is_some()
                        || stubs.iter().any(|s| s.id == *c))
            });
        }
        if on {
            if list.len() >= MAX_PINNED {
                return Err(EngineError::TooManyPinned);
            }
            list.push(chat);
        }
        let raw: Vec<u8> = list.iter().flat_map(|c| c.0).collect();
        self.inner.store.lock().expect("store").set_setting(PINNED, &raw)?;
        Ok(())
    }

    /// Без звука и уведомлений для этого контакта (сообщения приходят как обычно).
    pub fn set_muted(&self, contact: ContactId, muted: bool) -> Result<()> {
        self.inner.store.lock().expect("store").set_setting(&mute_key(contact), &[u8::from(muted)])?;
        self.inner.tell_own(&device::ToOwn::Muted { chat: contact, on: muted });
        Ok(())
    }

    /// Поиск по переписке: текст и имена файлов, без учёта регистра, новые первыми.
    pub fn search(&self, contact: ContactId, query: &str) -> Result<Vec<Message>> {
        let t = now();
        let mut found = self.inner.store.lock().expect("store").search(contact, query, SEARCH_LIMIT)?;
        found.retain(|m| m.timer.is_none() && (m.expires_at == 0 || m.expires_at > t));
        Ok(found)
    }

    /// Переписка прочитана до последнего сообщения (счётчик непрочитанного — в ноль).
    pub fn mark_read(&self, contact: ContactId) -> Result<()> {
        let store = self.inner.store.lock().expect("store");
        let Some(last) = store.messages(contact, None, 1)?.pop() else { return Ok(()) };
        if read_mark(&store, contact) < last.seq {
            store.set_setting(&read_key(contact), &last.seq.to_be_bytes())?;
        }
        Ok(())
    }

    /// Таймер исчезающих сообщений, который получит новый чат.
    pub fn new_chat_timer(&self) -> u32 {
        self.inner.new_chat_timer()
    }

    pub fn set_new_chat_timer(&self, secs: u32) -> Result<()> {
        if !TIMERS.contains(&secs) {
            return Err(EngineError::BadTimer);
        }
        self.inner.store.lock().expect("store").set_setting(NEW_CHAT_TIMER_SETTING, &secs.to_be_bytes())?;
        Ok(())
    }

    /// Маскировочный трафик (пустышки собеседникам) включён.
    pub fn cover_traffic(&self) -> bool {
        self.inner.cover_on.load(Ordering::Relaxed)
    }

    /// Обмен мостами с контактами (отдавать свои публичные, принимать чужие).
    pub fn share_bridges(&self) -> bool {
        self.inner.share_bridges_on()
    }

    pub fn set_share_bridges(&self, on: bool) -> Result<()> {
        let store = self.inner.store.lock().expect("store");
        store.set_setting(SHARE_BRIDGES_SETTING, if on { b"1" } else { b"0" })?;
        if !on {
            // Выключили — и полученные от контактов больше не пробуем.
            store.set_setting(FRIEND_BRIDGES_SETTING, b"")?;
        }
        Ok(())
    }

    /// Сколько мостов прислали контакты (их Опал пробует после остальных).
    pub fn friend_bridges(&self) -> usize {
        setting_lines(&self.inner, FRIEND_BRIDGES_SETTING).len()
    }

    pub fn set_cover_traffic(&self, on: bool) -> Result<()> {
        self.inner.store.lock().expect("store").set_setting(COVER_SETTING, &[u8::from(on)])?;
        self.inner.cover_on.store(on, Ordering::Relaxed);
        Ok(())
    }

    pub fn pending_invites(&self) -> Result<Vec<(ContactId, String, u64)>> {
        let list = self.inner.store.lock().expect("store").pending_invites()?;
        Ok(list.into_iter().filter(|p| p.id != device::LINK_ID).map(|p| (p.id, p.name, p.invite.expires_at)).collect())
    }

    /// Переписка: последние `limit` сообщений (до `before`, если листаем назад).
    pub fn messages(&self, contact: ContactId, before: Option<i64>, limit: usize) -> Result<Vec<Message>> {
        let t = now();
        let mut list = self.inner.store.lock().expect("store").messages(contact, before, limit)?;
        // Истёкшее, но ещё не стёртое (задача стирания вот-вот дойдёт) не показываем.
        list.retain(|m| m.expires_at == 0 || m.expires_at > t);
        Ok(list)
    }

    /// Создаёт приглашение. `name` — как назвать контакт, когда тот ответит.
    pub fn create_invite(&self, name: &str) -> Result<InviteInfo> {
        if !self.inner.devices().main {
            return Err(EngineError::NotMain);
        }
        let t = now();
        let (invite, pending) = {
            let mut identity = self.inner.identity.lock().expect("identity");
            let made = identity.create_invite(self.inner.invite_relays(), t, self.inner.config.invite_ttl.as_secs())?;
            self.inner.store.lock().expect("store").save_identity(&identity)?;
            made
        };
        let id = ContactId::random();
        let record = PendingRecord { id, name: name.to_string(), relays: invite.relays.clone(), created_at: t, invite: pending };
        self.inner.store.lock().expect("store").put_pending(&record)?;
        let info = InviteInfo { id, name: name.to_string(), link: invite.to_link()?, expires_at: invite.expires_at };
        spawn_peer(&self.inner, id, PeerState::Pending(record));
        Ok(info)
    }

    /// Принимает приглашение (текст из QR или ссылку) и пишет первое сообщение.
    pub fn accept_invite(&self, link: &str, name: &str, first_message: &str) -> Result<ContactId> {
        check_text(first_message)?;
        if !self.inner.devices().main {
            return Err(EngineError::NotMain);
        }
        let invite = Invite::parse(link)?;
        // Повторное принятие того же приглашения (ссылку вставили дважды) не должно
        // заводить второй контакт: собеседник ответит только одному из них.
        let used_key = accepted_invite_setting(&invite);
        {
            let store = self.inner.store.lock().expect("store");
            if let Some(raw) = store.setting(&used_key)? {
                if let Ok(bytes) = <[u8; 16]>::try_from(&raw[..]) {
                    let id = ContactId(bytes);
                    if store.contacts()?.iter().any(|c| c.id == id) {
                        return Err(EngineError::InviteUsed(id));
                    }
                }
            }
        }
        let t = now();
        let (conversation, packet) = self
            .inner
            .identity
            .lock()
            .expect("identity")
            .accept_invite(&invite, &payload::text(first_message), t)?;
        let event = envelope::wrap(&packet, t, self.inner.config.event_ttl.as_secs())?;
        let contact =
            Contact::new(ContactId::random(), name.to_string(), invite.relays.clone(), t, conversation);
        let msg = self
            .inner
            .store
            .lock()
            .expect("store")
            // С номером события: на первое сообщение тоже можно ответить, поставить
            // реакцию, исправить его и удалить у всех.
            .record_outgoing_with(
                &contact,
                t,
                first_message,
                &event.as_json(),
                MessageMeta { event_id: Some(event.id.to_bytes()), ..Default::default() },
            )?;
        let id = contact.id;
        let _ = self.inner.store.lock().expect("store").set_setting(&used_key, &id.0);
        self.inner.emit(EngineEvent::Message(msg));
        spawn_peer(&self.inner, id, PeerState::Contact(Box::new(contact)));
        device::on_new_contact(&self.inner, id);
        Ok(id)
    }

    /// Отправляет сообщение. Возвращается, как только сообщение зашифровано и
    /// сохранено; доставку сообщит событие [`EngineEvent::Delivery`].
    pub async fn send(&self, contact: ContactId, text: &str) -> Result<Message> {
        self.send_reply(contact, text, None).await
    }

    /// Ответ на сообщение `to` (номер в этой переписке): у обоих оно будет
    /// процитировано. `None` — обычное сообщение.
    pub async fn send_reply(&self, contact: ContactId, text: &str, to: Option<i64>) -> Result<Message> {
        check_text(text)?;
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(contact, Cmd::Send { text: text.to_string(), quote: to, reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Поправить своё текстовое сообщение (в течение суток после отправки).
    /// Собеседник увидит новый текст с отметкой «изменено».
    pub async fn edit(&self, contact: ContactId, seq: i64, text: &str) -> Result<Message> {
        check_text(text)?;
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(contact, Cmd::Edit { seq, text: text.to_string(), reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Моя реакция на сообщение (одна из [`REACTIONS`]; пустая — убрать).
    pub async fn react(&self, contact: ContactId, seq: i64, emoji: &str) -> Result<Message> {
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(contact, Cmd::React { seq, emoji: emoji.to_string(), reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Отправляет фото или видео. Возвращается, когда файл зашифрован и стоит в
    /// очереди; ход отправки — события [`EngineEvent::Progress`].
    pub async fn send_media(&self, contact: ContactId, draft: MediaDraft) -> Result<Message> {
        if draft.data.is_empty() {
            return Err(EngineError::Empty);
        }
        if draft.data.len() > MAX_MEDIA {
            return Err(EngineError::MediaTooLarge);
        }
        let mut draft = draft;
        if draft.kind == MediaKind::File {
            draft.name = safe_file_name(&draft.name);
            draft.thumb.clear();
            (draft.width, draft.height, draft.duration_ms) = (0, 0, 0);
        }
        if draft.caption.len() > MAX_CAPTION || draft.thumb.len() > MAX_THUMB {
            return Err(EngineError::TooLong);
        }
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(contact, Cmd::SendMedia { draft: Box::new(draft), reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Файл сообщения целиком или `None`, если он ещё не пришёл (или стёрт).
    pub fn media(&self, contact: ContactId, seq: i64) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let store = self.inner.store.lock().expect("store");
        let Some(msg) = store.message(contact, seq)? else { return Ok(None) };
        if msg.expires_at != 0 && msg.expires_at <= now() {
            return Ok(None);
        }
        let Some(info) = msg.media else { return Ok(None) };
        let chunks = info.chunks();
        let Some(parts) = store.parts(&info.id, chunks)? else { return Ok(None) };
        drop(store);
        let mut out = Zeroizing::new(Vec::with_capacity(info.size as usize));
        for (i, sealed) in parts.iter().enumerate() {
            let plain = media::open(&info.key, &info.id, i as u32, chunks, sealed).ok_or(EngineError::MediaBroken)?;
            out.extend_from_slice(&plain);
        }
        if out.len() != info.size as usize {
            return Err(EngineError::MediaBroken);
        }
        Ok(Some(out))
    }

    /// Сколько частей файла уже есть (у исходящего — все).
    pub fn media_have(&self, msg: &Message) -> u32 {
        match &msg.media {
            Some(info) if msg.outgoing => info.chunks(),
            Some(info) => self.inner.store.lock().expect("store").part_count(&info.id).unwrap_or(0),
            None => 0,
        }
    }

    /// Включает, меняет или выключает (0) исчезающие сообщения в чате. Собеседник
    /// получает служебное сообщение, и таймер становится общим для обоих.
    pub async fn set_timer(&self, contact: ContactId, secs: u32) -> Result<Message> {
        if !TIMERS.contains(&secs) {
            return Err(EngineError::BadTimer);
        }
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(contact, Cmd::SetTimer { secs, reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Удалить сообщение. `everyone` — и у собеседника (только своё сообщение).
    /// Неотправленное просто исчезает из очереди; файл, который ещё уходит,
    /// отменяется у обоих, даже если выбрано «у меня» — иначе у собеседника
    /// навсегда осталась бы недогруженная картинка.
    pub async fn delete_message(&self, contact: ContactId, seq: i64, everyone: bool) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(contact, Cmd::DeleteMessage { seq, everyone, reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Переименовать контакт (имя видно только вам).
    pub async fn rename(&self, contact: ContactId, name: &str) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(contact, Cmd::Rename { name: name.to_string(), reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Удаляет контакт (или неотвеченное приглашение) со всей перепиской.
    pub async fn delete(&self, contact: ContactId) -> Result<()> {
        let handle = self.inner.peers.lock().expect("peers").remove(&contact);
        if let Some(h) = handle {
            h.task.abort();
            let _ = h.task.await;
        }
        self.inner.tell_own(&device::ToOwn::Deleted { chat: contact });
        let mut store = self.inner.store.lock().expect("store");
        store.delete_pending(contact)?;
        store.delete_contact(contact)?;
        store.delete_contact_stub(contact)?;
        let _ = store.set_setting(&read_key(contact), &[]);
        let _ = store.set_setting(&format!("{BRIDGES_SENT_SETTING}{}", contact.to_hex()), &[]);
        let _ = store.set_setting(&mute_key(contact), &[]);
        Ok(())
    }

    /// Ставит, меняет или убирает PIN. Старый PIN проверяется заново.
    pub fn change_pin(&self, device_key: &[u8; 32], old_pin: Option<&str>, new_pin: Option<&str>) -> Result<()> {
        Ok(self.inner.store.lock().expect("store").change_pin(device_key, old_pin, new_pin)?)
    }

    /// Ставит или убирает (`None`) PIN под принуждением. Нужен текущий обычный PIN.
    pub fn set_duress_pin(&self, device_key: &[u8; 32], pin: &str, duress: Option<&str>) -> Result<()> {
        Ok(self.inner.store.lock().expect("store").set_duress_pin(device_key, pin, duress)?)
    }

    /// Свои мосты пользователя (как их сохранили).
    pub fn bridges(&self) -> Result<Vec<String>> {
        Ok(own_bridges(&self.inner))
    }

    /// Сохраняет свои мосты (пустой список — убрать). Если Опал сейчас не в сети,
    /// подключение сразу перезапускается и первым пробует новый мост.
    /// Возвращает `true`, если подключение перезапущено.
    pub async fn set_bridges(&self, lines: &[String]) -> Result<bool> {
        let lines = PluggableTransports::parse_bridges(lines)?;
        self.inner.store.lock().expect("store").set_setting(BRIDGES_SETTING, lines.join("\n").as_bytes())?;
        let bridges_usable = matches!(&self.inner.config.network, NetworkMode::Tor { transports: Some(_), .. });
        let online = matches!(*self.inner.status.lock().expect("status"), NetStatus::Online(_));
        if online || !bridges_usable {
            return Ok(false);
        }
        let old = self.net_task.lock().expect("net_task").take();
        if let Some(old) = old {
            old.abort();
            let _ = old.await;
        }
        let first = lines.first().and_then(|l| PluggableTransports::kind_of(l)).map(Route::Bridge);
        let task = tokio::spawn(run_network(self.inner.clone(), first));
        *self.net_task.lock().expect("net_task") = Some(task);
        Ok(true)
    }

    /// Что известно о мостах от Tor Project.
    pub fn auto_bridges(&self) -> AutoBridges {
        let lines = setting_lines(&self.inner, AUTO_BRIDGES_SETTING);
        let count = |k| lines.iter().filter(|l| PluggableTransports::kind_of(l) == Some(k)).count();
        AutoBridges {
            webtunnel: count(BridgeKind::WebTunnel),
            obfs4: count(BridgeKind::Obfs4),
            at: setting_u64(&self.inner, AUTO_BRIDGES_AT),
            country_device: self.inner.config.country.clone(),
            country_chosen: setting_text(&self.inner, COUNTRY_SETTING),
        }
    }

    /// Выбрать страну для мостов вручную (`None` — как на устройстве).
    ///
    /// Страна сменилась — со следующего запуска Опал подключается как впервые в
    /// ней: прошлый удачный путь забывается, а мосты для неё запрашиваются заново.
    pub fn set_bridge_country(&self, country: Option<&str>) -> Result<()> {
        let before = bridge_country(&self.inner);
        let chosen = match country.map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) if c.len() == 2 && c.chars().all(|ch| ch.is_ascii_alphabetic()) => c.to_ascii_lowercase(),
            Some(_) => return Err(EngineError::NoCountry),
            None => String::new(),
        };
        let store = self.inner.store.lock().expect("store");
        store.set_setting(COUNTRY_SETTING, chosen.as_bytes())?;
        drop(store);
        if bridge_country(&self.inner) != before {
            let store = self.inner.store.lock().expect("store");
            store.set_setting(ROUTE_SETTING, b"")?;
            store.set_setting(AUTO_BRIDGES_AT, b"")?;
        }
        Ok(())
    }

    /// Получить свежие мосты у Tor Project сейчас. Возвращает, сколько получено
    /// (0 — для этой страны особые мосты не нужны). Пригодятся со следующего подключения.
    pub async fn refresh_bridges(&self) -> Result<usize> {
        let tor = match &*self.inner.net.borrow() {
            Some(Net::Tor(t)) => t.clone(),
            _ => return Err(EngineError::Offline),
        };
        fetch_bridges(&self.inner, &tor).await
    }

    /// Для тестов: сеть «сменилась» (как при переходе на свежий WebTunnel) —
    /// контакты переподключаются к релеям заново.
    #[doc(hidden)]
    pub fn renew_network(&self) {
        let net = self.inner.net.borrow().clone();
        self.inner.net.send_replace(net);
    }

    /// Уничтожить всё: остановиться, затереть мастер-ключ, удалить файлы.
    pub async fn wipe(self) -> Result<()> {
        Ok(self.shutdown().await?.wipe()?)
    }

    async fn peer_cmd(&self, contact: ContactId, cmd: Cmd) -> Result<()> {
        let tx = self.inner.peers.lock().expect("peers").get(&contact).map(|h| h.cmds.clone()).ok_or(EngineError::UnknownContact)?;
        tx.send(cmd).await.map_err(|_| EngineError::Stopped)
    }

    /// Останавливает всё и возвращает хранилище (например, чтобы его уничтожить).
    pub async fn shutdown(mut self) -> Result<Store> {
        for task in self.stop_tasks() {
            let _ = task.await;
        }
        let inner = self.inner.clone();
        drop(self);
        let inner = Arc::try_unwrap(inner).map_err(|_| EngineError::Stopped)?;
        Ok(inner.store.into_inner().expect("store"))
    }

    /// Останавливает все задачи движка; возвращает их, чтобы можно было дождаться.
    fn stop_tasks(&mut self) -> Vec<JoinHandle<()>> {
        let mut tasks: Vec<JoinHandle<()>> = self.net_task.get_mut().expect("net_task").take().into_iter().collect();
        tasks.extend(self.expiry_task.get_mut().expect("expiry_task").take());
        tasks.extend(self.inner.peers.lock().expect("peers").drain().map(|(_, h)| h.task));
        for t in &tasks {
            t.abort();
        }
        tasks
    }
}

impl Drop for Engine {
    /// Движок, который просто выбросили, тоже останавливает свои задачи:
    /// иначе они продолжали бы ходить в сеть.
    fn drop(&mut self) {
        self.stop_tasks();
    }
}

fn own_bridges(inner: &Inner) -> Vec<String> {
    setting_lines(inner, BRIDGES_SETTING)
}

/// Мосты от контактов, которых ещё нет в списках `pts` (если обмен включён).
fn friend_bridges(inner: &Inner, pts: &PluggableTransports) -> Vec<String> {
    if !inner.share_bridges_on() {
        return Vec::new();
    }
    setting_lines(inner, FRIEND_BRIDGES_SETTING)
        .into_iter()
        .filter(|l| PluggableTransports::kind_of(l).is_some_and(|k| !pts.bridges(k).contains(l)))
        .collect()
}

fn setting_text(inner: &Inner, name: &str) -> Option<String> {
    let raw = inner.store.lock().expect("store").setting(name).ok().flatten()?;
    String::from_utf8(raw.to_vec()).ok().filter(|s| !s.is_empty())
}

fn setting_lines(inner: &Inner, name: &str) -> Vec<String> {
    setting_text(inner, name).map(|s| s.lines().map(str::to_string).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

fn setting_u64(inner: &Inner, name: &str) -> u64 {
    setting_text(inner, name).and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// Страна для мостов: выбранная вручную, иначе — устройства.
fn bridge_country(inner: &Inner) -> Option<String> {
    setting_text(inner, COUNTRY_SETTING).or_else(|| inner.config.country.clone()).filter(|c| c.len() == 2)
}

/// Спрашивает у Tor Project мосты для страны и сохраняет их. Если сейчас Опал
/// держится на медленном Snowflake или meek, а пришёл WebTunnel, — Опал сразу
/// пробует перейти на него ([`upgrade_to_webtunnel`]), а со следующего
/// подключения он в любом случае первый.
async fn fetch_bridges(inner: &Arc<Inner>, tor: &Tor) -> Result<usize> {
    let country = bridge_country(inner).ok_or(EngineError::NoCountry)?;
    let lines = tor.fetch_bridges(&country).await?;
    let store = inner.store.lock().expect("store");
    store.set_setting(AUTO_BRIDGES_AT, now().to_string().as_bytes())?;
    if lines.is_empty() {
        return Ok(0);
    }
    store.set_setting(AUTO_BRIDGES_SETTING, lines.join("\n").as_bytes())?;
    let slow = matches!(tor.route(), Route::Bridge(BridgeKind::Snowflake | BridgeKind::Meek));
    let webtunnel = lines.iter().any(|l| PluggableTransports::kind_of(l) == Some(BridgeKind::WebTunnel));
    if slow && webtunnel {
        store.set_setting(ROUTE_SETTING, Route::Bridge(BridgeKind::WebTunnel).id().as_bytes())?;
        drop(store);
        tokio::spawn(upgrade_to_webtunnel(inner.clone()));
    }
    Ok(lines.len())
}

/// Опал держится на медленном Snowflake или meek, а свежий WebTunnel уже есть:
/// рядом поднимается второй клиент Tor через WebTunnel. Когда он подключится,
/// контакты переходят на него — каждый, как только ничего не отправляет
/// (peer.rs), — а прежний клиент засыпает. Не вышло — остаёмся, где были.
async fn upgrade_to_webtunnel(inner: Arc<Inner>) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    upgrade_once(&inner).await;
    BUSY.store(false, Ordering::Release);
}

async fn upgrade_once(inner: &Inner) {
    let NetworkMode::Tor { dirs, transports: Some(builtin) } = &inner.config.network else { return };
    let mut pts = builtin.clone();
    let _ = pts.prepend_bridges(setting_lines(inner, AUTO_BRIDGES_SETTING));
    let _ = pts.prepend_bridges(own_bridges(inner));
    let _ = pts.add_bridges(friend_bridges(inner, &pts));
    pts.retain_only(BridgeKind::WebTunnel);
    if pts.available().is_empty() {
        return;
    }
    // Мосты прежнего клиента — те, что запущены до нового.
    let old_bridges = PtProcesses::snapshot(pts.binaries());
    let mut options = TorOptions::new(dirs.clone());
    options.transports = Some(pts);
    let Ok(tor) = Tor::start_route(&options, Route::Bridge(BridgeKind::WebTunnel), |_| {}).await else { return };
    let current = match &*inner.net.borrow() {
        Some(Net::Tor(old)) if old.route() != tor.route() => Some(old.clone()),
        _ => None,
    };
    let Some(old) = current else {
        // Переходить уже не с чего (сеть сменилась, пока подключались): новый не нужен.
        tor.retire();
        old_bridges.newer().stop();
        return;
    };
    let route = tor.route();
    inner.net.send_replace(Some(Net::Tor(tor)));
    old.retire();
    inner.emit(EngineEvent::Network(NetStatus::Online(route.name().to_string())));
    tokio::spawn(close_when_unused(old, old_bridges));
}

/// Как часто проверять, ушли ли все контакты с прежнего клиента, и сколько ждать
/// самое большее (файл может отправляться долго).
const OLD_TOR_CHECK: Duration = Duration::from_secs(10);
const OLD_TOR_PATIENCE: Duration = Duration::from_secs(30 * 60);

/// Закрывает мосты прежнего клиента Tor, когда им больше никто не пользуется:
/// контакты переезжают на новый, только когда ничего не отправляют (peer.rs).
async fn close_when_unused(old: Tor, bridges: PtProcesses) {
    let started = tokio::time::Instant::now();
    while old.users() > 1 && started.elapsed() < OLD_TOR_PATIENCE {
        tokio::time::sleep(OLD_TOR_CHECK).await;
    }
    bridges.stop();
}

/// После подключения через мост: раз в несколько дней — свежие мосты.
/// Когда Tor работает напрямую, мосты не нужны, и сервис мостов не спрашиваем.
async fn auto_refresh_bridges(inner: Arc<Inner>, tor: Tor) {
    if tor.route() == Route::Direct || bridge_country(&inner).is_none() {
        return;
    }
    if now().saturating_sub(setting_u64(&inner, AUTO_BRIDGES_AT)) < AUTO_BRIDGES_EVERY {
        return;
    }
    // Не сразу: сначала пусть поднимутся соединения с релеями.
    tokio::time::sleep(Duration::from_secs(20)).await;
    let _ = fetch_bridges(&inner, &tor).await;
}

/// Имя настройки «приглашение уже принято»: по хэшу его секрета, сам секрет не храним.
fn accepted_invite_setting(invite: &Invite) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::new().chain_update(b"opal-accepted-invite-v1").chain_update(invite.secret).finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("accepted_invite:{hex}")
}

fn check_text(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(EngineError::Empty);
    }
    if text.len() > MAX_TEXT {
        return Err(EngineError::TooLong);
    }
    Ok(())
}

fn spawn_peer(inner: &Arc<Inner>, id: ContactId, state: PeerState) {
    let (tx, rx) = mpsc::channel(64);
    let task = tokio::spawn(peer::run(inner.clone(), id, state, rx));
    if let Some(old) = inner.peers.lock().expect("peers").insert(id, PeerHandle { cmds: tx, task }) {
        old.task.abort();
    }
}

/// Поднимает сеть и держит её. Tor пробуется по лестнице; если не вышло — снова через минуту.
async fn run_network(inner: Arc<Inner>, mut last_route: Option<Route>) {
    let (dirs, transports) = match &inner.config.network {
        NetworkMode::DirectWithConsent => {
            inner.net.send_replace(Some(Net::Direct));
            inner.emit(EngineEvent::Network(NetStatus::Online("напрямую, без Tor".into())));
            return;
        }
        NetworkMode::Tor { dirs, transports } => (dirs.clone(), transports.clone()),
    };
    loop {
        let mut options = TorOptions::new(dirs.clone());
        options.transports = transports.clone();
        // Где Tor блокируют — сразу мосты, без долгой и заметной прямой попытки.
        options.bridges_first = bridge_country(&inner).is_some_and(|c| tor_censored(&c));
        // Свои мосты — раньше встроенных. Читаем на каждой попытке: их могли поменять.
        // Если неизвестно, какой путь сработал прошлый раз, начинаем с них же: свой
        // мост ставят как раз тогда, когда прямой Tor и встроенные мосты не проходят.
        let mut own_first = None;
        if let Some(t) = options.transports.as_mut() {
            // Полученные от Tor Project — перед встроенными, свои — перед всеми.
            let _ = t.prepend_bridges(setting_lines(&inner, AUTO_BRIDGES_SETTING));
            let own = own_bridges(&inner);
            own_first = own.first().and_then(|l| PluggableTransports::kind_of(l)).map(Route::Bridge);
            let _ = t.prepend_bridges(own);
            // Присланные контактами — после всех остальных (держатель моста видит IP).
            let _ = t.add_bridges(friend_bridges(&inner, t));
        }
        options.last_good = last_route.or(own_first);
        let events = inner.events.clone();
        let status = &inner.status;
        let send = |s: NetStatus| {
            *status.lock().expect("status") = s.clone();
            let _ = events.send(EngineEvent::Network(s));
        };
        let started = Tor::start_with_progress(
            options,
            |route| send(NetStatus::Trying(route.name().to_string())),
            |route, pct| send(NetStatus::Progress(route.name().to_string(), pct)),
        )
        .await;
        match started {
            Ok(tor) => {
                let route = tor.route();
                let _ = inner.store.lock().expect("store").set_setting(ROUTE_SETTING, route.id().as_bytes());
                let fresh = matches!(&inner.config.network, NetworkMode::Tor { transports: Some(_), .. });
                if fresh {
                    tokio::spawn(auto_refresh_bridges(inner.clone(), tor.clone()));
                }
                inner.net.send_replace(Some(Net::Tor(tor)));
                inner.emit(EngineEvent::Network(NetStatus::Online(route.name().to_string())));
                return;
            }
            Err(e) => {
                inner.emit(EngineEvent::Network(NetStatus::Offline(e.to_string())));
                last_route = None;
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        }
    }
}

/// Стирает исчезающие сообщения в срок. База перебирается при запуске и потом
/// только тогда, когда что-то действительно истекло. Проверка — не реже раза в
/// минуту: после сна телефона таймеры могут опаздывать, а часы — прыгать.
async fn run_expiry(inner: Arc<Inner>) {
    let mut rx = inner.expiry.subscribe();
    loop {
        let swept = {
            let mut store = inner.store.lock().expect("store");
            let r = store.expire(now());
            // Под той же блокировкой: сообщение, записанное после перебора, отметит себя само.
            if let Ok((_, next)) = &r {
                inner.expiry.send_replace(*next);
            }
            r
        };
        if let Ok((gone, _)) = swept {
            let mut by_contact: HashMap<ContactId, Vec<i64>> = HashMap::new();
            for (c, seq) in gone {
                by_contact.entry(c).or_default().push(seq);
            }
            for (contact, seqs) in by_contact {
                inner.emit(EngineEvent::Expired { contact, seqs });
            }
        }
        // Ждём, пока ближайший срок не наступит.
        loop {
            let next = *rx.borrow_and_update();
            let wait = match next {
                Some(at) if at <= now() => break,
                Some(at) => Duration::from_secs(at.saturating_sub(now())).min(Duration::from_secs(60)),
                None => Duration::from_secs(60),
            };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                changed = rx.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

fn read_key(contact: ContactId) -> String {
    format!("{READ_SETTING}{}", contact.to_hex())
}

/// До какого номера переписка прочитана (0 — ничего не отмечено).
fn read_mark(store: &Store, contact: ContactId) -> i64 {
    store
        .setting(&read_key(contact))
        .ok()
        .flatten()
        .and_then(|v| <[u8; 8]>::try_from(v.as_slice()).ok())
        .map_or(0, i64::from_be_bytes)
}

/// Входящие после отметки «прочитано»: без служебных отметок и истёкших.
fn unread_in(store: &Store, contact: ContactId) -> Result<u32> {
    let read = read_mark(store, contact);
    let t = now();
    let recent = store.messages(contact, None, UNREAD_CAP)?;
    let n = recent
        .iter()
        .filter(|m| !m.outgoing && m.seq > read && m.timer.is_none() && (m.expires_at == 0 || m.expires_at > t))
        .count();
    Ok(n as u32)
}

fn mute_key(contact: ContactId) -> String {
    format!("{MUTE_SETTING}{}", contact.to_hex())
}

/// Имя файла, которое безопасно показать и предложить при сохранении: без
/// папок (только последняя часть пути), без управляющих символов и знаков,
/// запрещённых в Windows, не длиннее 200 байт. Пустое — «файл».
pub(crate) fn safe_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = last
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let short = payload::clip(trimmed, payload::MAX_FILE_NAME);
    if short.is_empty() { "файл".to_string() } else { short.to_string() }
}
