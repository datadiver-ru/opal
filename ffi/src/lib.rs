//! C-интерфейс движка Опала для приложения (Flutter через dart:ffi).
//!
//! Нарочно маленький: шесть функций, всё остальное — JSON. Каждый вызов интерфейса
//! виден в одном месте (`call`), кодогенерации нет.
//!
//! ```text
//! opal_store_state(path)          -> 0 нет хранилища, 1 есть без PIN, 2 есть с PIN, -1 ошибка
//! opal_open(config_json)          -> {"ok":{"handle":N}} | {"err":{...}}
//! opal_call(handle, request_json) -> {"ok":...} | {"err":{"kind":"...","message":"..."}}
//! opal_next_event(handle, ms)     -> событие JSON или NULL, если за `ms` ничего не случилось
//! opal_close(handle)
//! opal_free(string)               -> освободить любую строку, которую вернул Опал
//!
//! opal_send_media(handle, json, data, len, extra, extra_len) -> как opal_call
//! opal_media(handle, json, &len)  -> байты файла или NULL (ещё не пришёл / нет такого)
//! opal_free_bytes(ptr, len)       -> освободить байты от opal_media
//! ```
//!
//! Фото и видео идут через границу байтами, а не JSON: это мегабайты.
//!
//! Вызовы блокирующие — приложение делает их не в UI-потоке (Dart: Isolate.run).
//! Хэндл — номер в таблице, а не указатель: неверный хэндл даёт ошибку, а не падение.

mod device;
mod diag;
#[cfg(windows)]
pub mod procs;
pub mod wipe;

use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use opal_core::CoreError;
use base64::Engine as _;
use opal_engine::{
    GroupInfo,
    ContactId, ContactInfo, Delivery, Engine, EngineConfig, EngineError, EngineEvent, InviteInfo, MediaDraft, MediaKind, Message, NetStatus,
    NetworkMode,
};
use opal_media::MediaError;
use opal_store::{KdfParams, Store, StoreError};
use opal_transport::{PluggableTransports, TorDirs};
use serde_json::{json, Value};
use tokio::sync::broadcast;

struct App {
    rt: tokio::runtime::Runtime,
    engine: RwLock<Option<Engine>>,
    events: Mutex<broadcast::Receiver<EngineEvent>>,
    device_key: [u8; 32],
    /// Что ещё стереть при «Расколоть камень»: файл ключа устройства (Windows) и каталог Tor.
    device_key_file: Option<PathBuf>,
    tor_dir: Option<PathBuf>,
}

static APPS: Mutex<Option<HashMap<u64, Arc<App>>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

fn app(handle: u64) -> Option<Arc<App>> {
    APPS.lock().ok()?.as_ref()?.get(&handle).cloned()
}

// --- Строки через границу ---

/// # Safety
/// `s` — NULL или строка с нулём в конце.
unsafe fn read_str(s: *const c_char) -> Option<String> {
    if s.is_null() {
        return None;
    }
    // SAFETY: вызывающий передаёт корректную C-строку.
    unsafe { CStr::from_ptr(s) }.to_str().ok().map(str::to_owned)
}

fn out(v: Value) -> *mut c_char {
    // В JSON нулевых байтов нет (serde их экранирует), поэтому CString::new не откажет.
    CString::new(v.to_string()).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

fn err(kind: &str, message: impl std::fmt::Display) -> Value {
    json!({ "err": { "kind": kind, "message": message.to_string() } })
}

fn engine_err(e: EngineError) -> Value {
    let kind = match &e {
        EngineError::Store(StoreError::WrongKey) => "wrong_pin",
        EngineError::Store(_) => "store",
        EngineError::Core(CoreError::InviteExpired) => "invite_expired",
        EngineError::Core(CoreError::InviteMalformed | CoreError::InviteVersion(_) | CoreError::InviteRelay(_)) => "invite",
        EngineError::Core(_) => "crypto",
        EngineError::Transport(_) => "network",
        EngineError::UnknownContact => "unknown_contact",
        EngineError::TooLong => "too_long",
        EngineError::Empty => "empty",
        EngineError::Stopped => "stopped",
        EngineError::InviteUsed(_) => "invite_used",
        EngineError::BadTimer => "bad_request",
        EngineError::MediaTooLarge => "too_large",
        EngineError::MediaBroken => "media",
        EngineError::NoCountry => "no_country",
        EngineError::Offline => "offline",
        EngineError::CannotEdit => "cannot_edit",
        EngineError::NotAdmin => "not_admin",
        EngineError::GroupFull => "group_full",
        EngineError::NotMain => "not_main",
        EngineError::TooManyDevices => "too_many_devices",
        EngineError::TooManyPinned => "too_many_pinned",
        EngineError::NotEmpty => "not_empty",
        EngineError::NotReady => "not_ready",
    };
    err(kind, e)
}

// --- Преобразования в JSON ---

fn delivery(d: Delivery) -> &'static str {
    match d {
        Delivery::Sending => "sending",
        Delivery::Sent => "sent",
        Delivery::Failed => "failed",
        Delivery::Received => "received",
    }
}

/// `have` — сколько частей файла уже есть (для сообщений без файла не важно).
fn message(m: &Message, have: u32) -> Value {
    let media = m.media.as_ref().map(|x| {
        json!({
            "kind": match x.kind { MediaKind::Photo => "photo", MediaKind::Video => "video", MediaKind::File => "file", MediaKind::Voice => "voice" },
            "name": x.name,
            "size": x.size, "width": x.width, "height": x.height, "duration_ms": x.duration_ms,
            "chunks": x.chunks(), "have": have,
            "thumb": base64::engine::general_purpose::STANDARD.encode(&x.thumb),
        })
    });
    json!({
        "seq": m.seq, "contact": m.contact.to_hex(), "outgoing": m.outgoing,
        "at": m.at, "state": delivery(m.state), "text": m.text,
        "expires_at": m.expires_at, "timer": m.timer, "media": media,
        // «Удалить у всех» возможно: своё и с идентификатором события.
        "unsend": m.outgoing && m.event_id.is_some(),
        "reply": m.reply.as_ref().map(|r| json!({ "quote": r.quote, "mine": r.mine, "author": r.author.as_ref().map(hex) })),
        // В группе: кто написал (ключ личности участника).
        "author": m.author.as_ref().map(hex),
        "edited": m.edited,
        // Реакции: по эмодзи — сколько и есть ли моя.
        "reactions": reactions(&m.reactions),
        // Ответить можно на сообщение с идентификатором события.
        "quotable": m.event_id.is_some() && m.timer.is_none(),
    })
}

fn reactions(list: &[opal_engine::Reaction]) -> Value {
    let mut out: Vec<(String, u32, bool)> = Vec::new();
    for r in list {
        match out.iter_mut().find(|(e, _, _)| *e == r.emoji) {
            Some(x) => {
                x.1 += 1;
                x.2 |= r.mine;
            }
            None => out.push((r.emoji.clone(), 1, r.mine)),
        }
    }
    Value::Array(out.into_iter().map(|(emoji, count, mine)| json!({ "emoji": emoji, "count": count, "mine": mine })).collect())
}

/// Новое сообщение: у исходящего все части на месте, у входящего — придут (событие progress).
fn fresh(m: &Message) -> Value {
    message(m, if m.outgoing { m.media.as_ref().map_or(0, |x| x.chunks()) } else { 0 })
}

fn media_err(e: MediaError) -> Value {
    let kind = match e {
        MediaError::NotMp4 => "not_mp4",
        MediaError::TooLarge => "too_large",
        MediaError::BadImage | MediaError::Malformed => "media",
    };
    err(kind, e)
}

fn contact(c: &ContactInfo) -> Value {
    json!({
        "id": c.id.to_hex(), "name": c.name, "added_at": c.added_at, "safety_code": c.safety_code,
        "timer": c.timer, "unread": c.unread, "muted": c.muted, "devices": c.devices, "waiting": c.waiting,
    })
}

fn hex(b: &[u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn group(g: &GroupInfo) -> Value {
    json!({
        "id": g.id.to_hex(), "name": g.name, "admin": g.admin, "joining": g.joining, "left": g.left,
        "timer": g.timer, "unread": g.unread, "muted": g.muted, "added_at": g.added_at,
        "members": g.members.iter().map(|m| json!({
            "identity": hex(&m.identity), "nick": m.nick, "me": m.me, "admin": m.admin,
            "contact": m.contact.map(|c| c.to_hex()),
        })).collect::<Vec<_>>(),
        "invited": g.invited.iter().map(|c| c.to_hex()).collect::<Vec<_>>(),
    })
}

fn invite(i: &InviteInfo) -> Value {
    json!({ "id": i.id.to_hex(), "name": i.name, "link": i.link, "expires_at": i.expires_at })
}

fn status(s: &NetStatus) -> Value {
    match s {
        NetStatus::Starting => json!({ "state": "starting" }),
        NetStatus::Trying(r) => json!({ "state": "trying", "detail": r }),
        NetStatus::Progress(r, pct) => json!({ "state": "trying", "detail": r, "percent": pct }),
        NetStatus::Online(r) => json!({ "state": "online", "detail": r }),
        NetStatus::Offline(why) => json!({ "state": "offline", "detail": why }),
    }
}

fn event(e: &EngineEvent) -> Value {
    match e {
        EngineEvent::Network(s) => json!({ "type": "network", "status": status(s) }),
        EngineEvent::ContactAdded { contact } => json!({ "type": "contact_added", "contact": contact.to_hex() }),
        EngineEvent::InviteExpired { invite } => json!({ "type": "invite_expired", "invite": invite.to_hex() }),
        EngineEvent::Message(m) => json!({ "type": "message", "message": fresh(m) }),
        EngineEvent::Delivery { contact, seq, state } => {
            json!({ "type": "delivery", "contact": contact.to_hex(), "seq": seq, "state": delivery(*state) })
        }
        EngineEvent::Relay { contact, relay, connected } => {
            json!({ "type": "relay", "contact": contact.to_hex(), "relay": relay, "connected": connected })
        }
        EngineEvent::Expired { contact, seqs } => json!({ "type": "expired", "contact": contact.to_hex(), "seqs": seqs }),
        EngineEvent::Deleted { contact, seq } => json!({ "type": "deleted", "contact": contact.to_hex(), "seqs": [seq] }),
        EngineEvent::Edited(m) => json!({ "type": "edited", "message": message(m, m.media.as_ref().map_or(0, |x| x.chunks())) }),
        EngineEvent::Progress { contact, seq, done, total } => {
            json!({ "type": "progress", "contact": contact.to_hex(), "seq": seq, "done": done, "total": total })
        }
        EngineEvent::GroupInvited { group } => json!({ "type": "group_invited", "group": group.to_hex() }),
        EngineEvent::GroupChanged { group } => json!({ "type": "group_changed", "group": group.to_hex() }),
        EngineEvent::DevicesChanged => json!({ "type": "devices_changed" }),
        EngineEvent::Resync => json!({ "type": "resync" }),
    }
}

fn hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

// --- Функции для приложения ---

/// Есть ли хранилище и нужен ли PIN — чтобы показать нужный первый экран.
///
/// # Safety
/// `path` — C-строка с путём к файлу хранилища.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn opal_store_state(path: *const c_char) -> i32 {
    // SAFETY: см. выше.
    let Some(path) = (unsafe { read_str(path) }) else { return -1 };
    let path = Path::new(&path);
    if !Store::exists(path) {
        return 0;
    }
    match Store::has_pin(path) {
        Ok(false) => 1,
        Ok(true) => 2,
        Err(_) => -1,
    }
}

/// Открывает (или создаёт) хранилище и запускает движок.
///
/// Конфигурация: `{"store_path", "device_key": hex(32 байта) | "device_key_file": путь, "pin": строка|null,
/// "create": bool, "tor_dir", "pt_dir": путь|null, "direct": bool}`.
/// `direct: true` — без Tor; приложение передаёт его только после явного согласия.
///
/// # Safety
/// `config` — C-строка с JSON.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn opal_open(config: *const c_char) -> *mut c_char {
    // SAFETY: см. выше.
    let Some(text) = (unsafe { read_str(config) }) else { return out(err("bad_request", "нет конфигурации")) };
    out(open(&text).unwrap_or_else(|e| e))
}

fn open(text: &str) -> Result<Value, Value> {
    diag::init();
    let c: Value = serde_json::from_str(text).map_err(|e| err("bad_request", e))?;
    let s = |k: &str| c.get(k).and_then(Value::as_str);
    let store_path = PathBuf::from(s("store_path").ok_or_else(|| err("bad_request", "нет store_path"))?);
    // Ключ устройства: готовый (Android, из Keystore) или файл под защитой ОС (Windows, DPAPI) —
    // во втором случае ключ вообще не попадает в память интерфейса.
    let mut device_key = match (s("device_key"), s("device_key_file")) {
        (Some(hex), _) => hex32(hex).ok_or_else(|| err("bad_request", "неверный device_key"))?,
        (None, Some(file)) => device::load_or_create(Path::new(file)).map_err(|e| err("device_key", e))?,
        (None, None) => return Err(err("bad_request", "нет device_key")),
    };
    let pin = s("pin").filter(|p| !p.is_empty());
    let create = c.get("create").and_then(Value::as_bool).unwrap_or(false);

    let store = if create {
        Store::create(&store_path, &device_key, pin, KdfParams::DEFAULT)
    } else {
        match Store::open(&store_path, &device_key, pin) {
            // PIN под принуждением: молча раскалываем камень и открываем новый, пустой,
            // с этим же PIN. Снаружи это выглядит как обычный вход в нетронутый Опал.
            Err(StoreError::Duress) => {
                Store::destroy(&store_path).map_err(|e| err("store", e))?;
                // И следов прошлого Опала: новый ключ устройства, пустой каталог Tor.
                wipe::erase_traces(s("device_key_file").map(Path::new), s("tor_dir").map(Path::new));
                if let Some(file) = s("device_key_file") {
                    device_key = device::load_or_create(Path::new(file)).map_err(|e| err("device_key", e))?;
                }
                Store::create(&store_path, &device_key, pin, KdfParams::DEFAULT)
            }
            other => other,
        }
    }
    .map_err(|e| match e {
        StoreError::WrongKey => err("wrong_pin", e),
        StoreError::NotFound => err("not_found", e),
        StoreError::AlreadyExists => err("exists", e),
        e => err("store", e),
    })?;

    let network = if c.get("direct").and_then(Value::as_bool).unwrap_or(false) {
        NetworkMode::DirectWithConsent
    } else {
        let tor_dir = PathBuf::from(s("tor_dir").ok_or_else(|| err("bad_request", "нет tor_dir"))?);
        let transports = match s("pt_dir") {
            Some(dir) => Some(PluggableTransports::from_bundle(Path::new(dir)).map_err(|e| err("bridges", e))?),
            None => None,
        };
        NetworkMode::Tor { dirs: TorDirs::under(&tor_dir), transports }
    };
    let mut config = EngineConfig::new(network);
    config.device_name = s("device_name").unwrap_or("").chars().take(64).collect();
    config.country = s("country").filter(|c| c.len() == 2 && c.chars().all(|ch| ch.is_ascii_alphabetic())).map(str::to_ascii_lowercase);
    // Только для тестов интерфейса и движка: все соединения — на тестовый релей.
    if let Some(url) = s("connect_override") {
        config.connect_override = Some(url.to_string());
        config.relays = vec!["wss://relay.invalid".into()];
        config.reconnect_min = Duration::from_millis(100);
        config.reconnect_max = Duration::from_millis(400);
        config.tick = Duration::from_millis(200);
    }

    // Регистрация для «Тревоги» Адаманта (договор камней). Только Windows с обычной папкой данных.
    #[cfg(windows)]
    if s("device_key_file").is_some() {
        if let Some(dir) = store_path.parent() {
            let _ = wipe::register(dir);
        }
    }

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("opal").build().map_err(|e| err("runtime", e))?;
    let engine = rt.block_on(Engine::start(store, config)).map_err(engine_err)?;
    let events = engine.subscribe();
    let app = Arc::new(App {
        rt,
        engine: RwLock::new(Some(engine)),
        events: Mutex::new(events),
        device_key,
        device_key_file: s("device_key_file").map(PathBuf::from),
        tor_dir: s("tor_dir").map(PathBuf::from),
    });
    let handle = NEXT.fetch_add(1, Ordering::Relaxed);
    APPS.lock().map_err(|_| err("internal", "таблица"))?.get_or_insert_with(HashMap::new).insert(handle, app);
    Ok(json!({ "ok": { "handle": handle } }))
}

/// Вызов движка. Запрос: `{"method": "...", ...параметры}`.
///
/// # Safety
/// `request` — C-строка с JSON.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn opal_call(handle: u64, request: *const c_char) -> *mut c_char {
    // SAFETY: см. выше.
    let Some(text) = (unsafe { read_str(request) }) else { return out(err("bad_request", "нет запроса")) };
    let Some(app) = app(handle) else { return out(err("stopped", "движок не запущен")) };
    let req: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return out(err("bad_request", e)),
    };
    out(call(&app, handle, &req).map(|v| json!({ "ok": v })).unwrap_or_else(|e| e))
}

fn call(app: &App, handle: u64, req: &Value) -> Result<Value, Value> {
    let s = |k: &str| req.get(k).and_then(Value::as_str);
    let need = |k: &str| s(k).ok_or_else(|| err("bad_request", format!("нет «{k}»")));
    let contact_id = || need("contact").and_then(|h| ContactId::from_hex(h).ok_or_else(|| err("bad_request", "неверный contact")));
    let group_id = || need("group").and_then(|h| ContactId::from_hex(h).ok_or_else(|| err("bad_request", "неверный group")));
    let method = need("method")?;
    // Синхронные методы движка (приглашения) запускают задачи — нужен контекст рантайма.
    let _rt = app.rt.enter();

    // Уничтожение забирает движок целиком.
    if method == "wipe" {
        let engine = app.engine.write().map_err(|_| err("internal", "блокировка"))?.take().ok_or_else(|| err("stopped", "движок остановлен"))?;
        let result = app.rt.block_on(engine.wipe());
        if result.is_ok() {
            // Мосты этой копии держат файлы в каталоге Tor — сначала их.
            #[cfg(windows)]
            procs::stop_own_bridges();
            wipe::erase_traces(app.device_key_file.as_deref(), app.tor_dir.as_deref());
        }
        if let Ok(mut apps) = APPS.lock() {
            apps.as_mut().map(|m| m.remove(&handle));
        }
        return result.map(|()| Value::Null).map_err(engine_err);
    }

    let guard = app.engine.read().map_err(|_| err("internal", "блокировка"))?;
    let engine = guard.as_ref().ok_or_else(|| err("stopped", "движок остановлен"))?;
    let e = engine_err;
    Ok(match method {
        "status" => status(&engine.status()),
        "identity" => {
            let key = engine.identity_key();
            json!({ "fingerprint": key.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>() })
        }
        "contacts" => Value::Array(engine.contacts().map_err(e)?.iter().map(contact).collect()),
        "pending" => Value::Array(
            engine
                .pending_invites()
                .map_err(e)?
                .into_iter()
                .map(|(id, name, expires_at)| json!({ "id": id.to_hex(), "name": name, "expires_at": expires_at }))
                .collect(),
        ),
        "messages" => {
            let before = req.get("before").and_then(Value::as_i64);
            let limit = req.get("limit").and_then(Value::as_u64).unwrap_or(50).min(500) as usize;
            Value::Array(engine.messages(contact_id()?, before, limit).map_err(e)?.iter().map(|m| message(m, engine.media_have(m))).collect())
        }
        "create_invite" => invite(&engine.create_invite(need("name")?).map_err(e)?),
        "accept_invite" => match engine.accept_invite(need("link")?, need("name")?, need("text")?) {
            Ok(id) => json!({ "contact": id.to_hex(), "existing": false }),
            // Уже принято: второй контакт не заводим, а сообщение отправляем в тот же чат.
            Err(EngineError::InviteUsed(id)) => {
                app.rt.block_on(engine.send(id, need("text")?)).map_err(e)?;
                json!({ "contact": id.to_hex(), "existing": true })
            }
            Err(other) => return Err(e(other)),
        },
        "send" => {
            let to = req.get("reply_to").and_then(Value::as_i64);
            fresh(&app.rt.block_on(engine.send_reply(contact_id()?, need("text")?, to)).map_err(e)?)
        }
        "edit" => {
            let seq = req.get("seq").and_then(Value::as_i64).ok_or_else(|| err("bad_request", "нет seq"))?;
            fresh(&app.rt.block_on(engine.edit(contact_id()?, seq, need("text")?)).map_err(e)?)
        }
        "react" => {
            let seq = req.get("seq").and_then(Value::as_i64).ok_or_else(|| err("bad_request", "нет seq"))?;
            let emoji = req.get("emoji").and_then(Value::as_str).unwrap_or("");
            let m = app.rt.block_on(engine.react(contact_id()?, seq, emoji)).map_err(e)?;
            message(&m, engine.media_have(&m))
        }
        "reactions" => json!(opal_engine::REACTIONS),
        "pinned" => Value::Array(engine.pinned().map_err(e)?.iter().map(|c| json!(c.to_hex())).collect()),
        "set_pinned" => {
            let on = req.get("on").and_then(Value::as_bool).unwrap_or(false);
            engine.set_pinned(contact_id()?, on).map_err(e)?;
            Value::Null
        }
        "search" => {
            let found = engine.search(contact_id()?, need("query")?).map_err(e)?;
            Value::Array(found.iter().map(|m| message(m, engine.media_have(m))).collect())
        }
        "set_muted" => {
            let muted = req.get("muted").and_then(Value::as_bool).unwrap_or(false);
            engine.set_muted(contact_id()?, muted).map_err(e)?;
            Value::Null
        }
        "set_timer" => {
            let secs = req.get("secs").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).ok_or_else(|| err("bad_request", "нет secs"))?;
            fresh(&app.rt.block_on(engine.set_timer(contact_id()?, secs)).map_err(e)?)
        }
        "timers" => json!(opal_engine::TIMERS),
        "mark_read" => {
            engine.mark_read(contact_id()?).map_err(e)?;
            Value::Null
        }
        "options" => json!({
            "new_chat_timer": engine.new_chat_timer(),
            "cover": engine.cover_traffic(),
            "share_bridges": engine.share_bridges(),
            "friend_bridges": engine.friend_bridges(),
        }),
        "set_options" => {
            if let Some(secs) = req.get("new_chat_timer").and_then(Value::as_u64) {
                let secs = u32::try_from(secs).map_err(|_| err("bad_request", "new_chat_timer"))?;
                engine.set_new_chat_timer(secs).map_err(e)?;
            }
            if let Some(on) = req.get("cover").and_then(Value::as_bool) {
                engine.set_cover_traffic(on).map_err(e)?;
            }
            if let Some(on) = req.get("share_bridges").and_then(Value::as_bool) {
                engine.set_share_bridges(on).map_err(e)?;
            }
            Value::Null
        }
        "rename" => {
            app.rt.block_on(engine.rename(contact_id()?, need("name")?)).map_err(e)?;
            Value::Null
        }
        "delete_message" => {
            let seq = req.get("seq").and_then(Value::as_i64).ok_or_else(|| err("bad_request", "нет seq"))?;
            let everyone = req.get("everyone").and_then(Value::as_bool).unwrap_or(false);
            app.rt.block_on(engine.delete_message(contact_id()?, seq, everyone)).map_err(e)?;
            Value::Null
        }
        "delete" => {
            app.rt.block_on(engine.delete(contact_id()?)).map_err(e)?;
            Value::Null
        }
        // --- Мои устройства ---
        "devices" => {
            let d = engine.devices().map_err(e)?;
            json!({
                "main": d.main,
                "removed": d.removed,
                "list": d.list.iter().map(|x| json!({
                    "identity": hex(&x.identity), "name": x.name, "added_at": x.added_at, "this": x.this, "main": x.main,
                })).collect::<Vec<_>>(),
            })
        }
        "device_link" => json!({ "link": engine.device_link().map_err(e)? }),
        "link_device" => {
            app.rt.block_on(engine.link_device(need("link")?, s("name").unwrap_or(""))).map_err(e)?;
            Value::Null
        }
        "unlink_device" => {
            let who = need("identity").and_then(|h| unhex(h).ok_or_else(|| err("bad_request", "неверный identity")))?;
            app.rt.block_on(engine.unlink_device(who)).map_err(e)?;
            Value::Null
        }
        // --- Группы ({"group"} — как contact: тот же вид идентификатора) ---
        "groups" => Value::Array(engine.groups().map_err(e)?.iter().map(group).collect()),
        "group_invites" => Value::Array(
            engine
                .group_invites()
                .map_err(e)?
                .iter()
                .map(|i| json!({ "group": i.group.to_hex(), "name": i.name, "from": i.from.to_hex(), "from_name": i.from_name, "at": i.at }))
                .collect(),
        ),
        "create_group" => json!({ "group": engine.create_group(need("name")?, s("nick").unwrap_or("")).map_err(e)?.to_hex() }),
        "invite_to_group" => {
            app.rt.block_on(engine.invite_to_group(group_id()?, contact_id()?)).map_err(e)?;
            Value::Null
        }
        "accept_group_invite" => {
            app.rt.block_on(engine.accept_group_invite(group_id()?, s("nick").unwrap_or(""))).map_err(e)?;
            Value::Null
        }
        "decline_group_invite" => {
            app.rt.block_on(engine.decline_group_invite(group_id()?)).map_err(e)?;
            Value::Null
        }
        "remove_from_group" => {
            let who = need("identity").and_then(|h| unhex(h).ok_or_else(|| err("bad_request", "неверный identity")))?;
            app.rt.block_on(engine.remove_from_group(group_id()?, who)).map_err(e)?;
            Value::Null
        }
        "leave_group" => {
            app.rt.block_on(engine.leave_group(group_id()?)).map_err(e)?;
            Value::Null
        }
        "delete_group" => {
            app.rt.block_on(engine.delete_group(group_id()?)).map_err(e)?;
            Value::Null
        }
        "bridges" => json!(engine.bridges().map_err(e)?),
        "auto_bridges" => {
            let a = engine.auto_bridges();
            json!({
                "webtunnel": a.webtunnel, "obfs4": a.obfs4, "at": a.at,
                "country_device": a.country_device, "country_chosen": a.country_chosen,
            })
        }
        "set_bridge_country" => {
            engine.set_bridge_country(req.get("country").and_then(Value::as_str)).map_err(e)?;
            Value::Null
        }
        "refresh_bridges" => json!(app.rt.block_on(engine.refresh_bridges()).map_err(e)?),
        "set_bridges" => {
            let lines: Vec<String> = req
                .get("lines")
                .and_then(Value::as_array)
                .ok_or_else(|| err("bad_request", "нет lines"))?
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            let restarted = app.rt.block_on(engine.set_bridges(&lines)).map_err(|x| match x {
                // Неверная строка моста — отдельный вид ошибки: интерфейс покажет её у поля.
                EngineError::Transport(t) => err("bridges", t),
                x => engine_err(x),
            })?;
            json!({ "restarted": restarted })
        }
        "set_duress" => {
            engine.set_duress_pin(&app.device_key, need("pin")?, s("duress").filter(|p| !p.is_empty())).map_err(|x| match x {
                EngineError::Store(StoreError::DuressSameAsPin) => err("duress_same", x),
                x => engine_err(x),
            })?;
            Value::Null
        }
        "change_pin" => {
            engine.change_pin(&app.device_key, s("old").filter(|p| !p.is_empty()), s("new").filter(|p| !p.is_empty())).map_err(e)?;
            Value::Null
        }
        other => return Err(err("bad_request", format!("неизвестный метод «{other}»"))),
    })
}

/// # Safety
/// `ptr` — NULL или `len` байт, доступных для чтения.
unsafe fn read_bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        return &[];
    }
    // SAFETY: см. выше.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// Отправляет фото или видео. Запрос: `{"contact", "kind": "photo"|"video", "width", "height",
/// "duration_ms", "caption", "thumb_width", "thumb_height"}`.
///
/// - фото: `data` — пиксели RGBA `width`×`height` (приложение уже раскодировало
///   картинку с учётом поворота); здесь из них собирается новый JPEG без метаданных;
/// - видео: `data` — файл MP4/MOV (чистится здесь же), `extra` — кадр-обложка RGBA
///   `thumb_width`×`thumb_height` (может не быть).
///
/// # Safety
/// `request` — C-строка с JSON; `data`/`extra` — NULL или буферы указанной длины.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn opal_send_media(
    handle: u64,
    request: *const c_char,
    data: *const u8,
    len: usize,
    extra: *const u8,
    extra_len: usize,
) -> *mut c_char {
    // SAFETY: см. выше.
    let Some(text) = (unsafe { read_str(request) }) else { return out(err("bad_request", "нет запроса")) };
    let Some(app) = app(handle) else { return out(err("stopped", "движок не запущен")) };
    // SAFETY: см. выше.
    let (data, extra) = unsafe { (read_bytes(data, len), read_bytes(extra, extra_len)) };
    out(send_media(&app, &text, data, extra).map(|v| json!({ "ok": v })).unwrap_or_else(|e| e))
}

fn send_media(app: &App, text: &str, data: &[u8], extra: &[u8]) -> Result<Value, Value> {
    let req: Value = serde_json::from_str(text).map_err(|e| err("bad_request", e))?;
    let n = |k: &str| req.get(k).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
    let contact = req
        .get("contact")
        .and_then(Value::as_str)
        .and_then(ContactId::from_hex)
        .ok_or_else(|| err("bad_request", "неверный contact"))?;
    let caption = req.get("caption").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let draft = match req.get("kind").and_then(Value::as_str) {
        Some("photo") => {
            let p = opal_media::photo(data, n("width"), n("height")).map_err(media_err)?;
            MediaDraft { kind: MediaKind::Photo, data: p.jpeg, width: p.width, height: p.height, duration_ms: 0, thumb: p.thumb, caption, name: String::new() }
        }
        Some("video") => {
            let thumb = if extra.is_empty() {
                Vec::new()
            } else {
                opal_media::video_thumb(extra, n("thumb_width"), n("thumb_height")).map_err(media_err)?
            };
            let video = opal_media::video(data.to_vec()).map_err(media_err)?;
            MediaDraft { kind: MediaKind::Video, data: video, width: n("width"), height: n("height"), duration_ms: n("duration_ms"), thumb, caption, name: String::new() }
        }
        Some("file") => {
            let name = req.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            MediaDraft { kind: MediaKind::File, data: data.to_vec(), width: 0, height: 0, duration_ms: 0, thumb: Vec::new(), caption, name }
        }
        Some("voice") => {
            // `data` — PCM 16 бит моно с частотой `rate`; сжимаем здесь.
            let rate = match n("rate") {
                0 => opal_media::voice::RATE,
                r => r,
            };
            // `"encoded": true` (пересылка) — уже сжатое голосовое как есть.
            let (voice, thumb) = if req.get("encoded").and_then(Value::as_bool).unwrap_or(false) {
                let (_, pcm) = opal_media::voice::decode(data).map_err(media_err)?;
                let pcm: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
                (data.to_vec(), opal_media::voice::waveform(&pcm))
            } else {
                (opal_media::voice::encode(data, rate).map_err(media_err)?, opal_media::voice::waveform(data))
            };
            let duration_ms = opal_media::voice::duration_ms(&voice).unwrap_or(0);
            MediaDraft { kind: MediaKind::Voice, data: voice, width: 0, height: 0, duration_ms, thumb, caption, name: String::new() }
        }
        _ => return Err(err("bad_request", "kind: photo, video, voice или file")),
    };
    let _rt = app.rt.enter();
    let guard = app.engine.read().map_err(|_| err("internal", "блокировка"))?;
    let engine = guard.as_ref().ok_or_else(|| err("stopped", "движок остановлен"))?;
    Ok(fresh(&app.rt.block_on(engine.send_media(contact, draft)).map_err(engine_err)?))
}

/// Файл сообщения `{"contact", "seq", "wav"?}`: байты (JPEG, MP4, файл; голосовое
/// с `"wav": true` — WAV) или NULL, если его
/// ещё нет целиком. Длина — в `*out_len`. Освобождать через [`opal_free_bytes`].
///
/// # Safety
/// `request` — C-строка с JSON, `out_len` — указатель на u64.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn opal_media(handle: u64, request: *const c_char, out_len: *mut u64) -> *mut u8 {
    if out_len.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: см. выше.
    unsafe { *out_len = 0 };
    // SAFETY: см. выше.
    let Some(text) = (unsafe { read_str(request) }) else { return std::ptr::null_mut() };
    let Some(app) = app(handle) else { return std::ptr::null_mut() };
    let Ok(req) = serde_json::from_str::<Value>(&text) else { return std::ptr::null_mut() };
    let contact = req.get("contact").and_then(Value::as_str).and_then(ContactId::from_hex);
    let seq = req.get("seq").and_then(Value::as_i64);
    let (Some(contact), Some(seq)) = (contact, seq) else { return std::ptr::null_mut() };
    let Ok(guard) = app.engine.read() else { return std::ptr::null_mut() };
    let Some(engine) = guard.as_ref() else { return std::ptr::null_mut() };
    let Ok(Some(bytes)) = engine.media(contact, seq) else { return std::ptr::null_mut() };
    // Копия в буфер, который отдадим наружу; Zeroizing сотрёт свою при выходе.
    // Голосовое по `"wav": true` — сразу WAV для проигрывания из памяти.
    let boxed: Box<[u8]> = if req.get("wav").and_then(Value::as_bool).unwrap_or(false) {
        let Ok(wav) = opal_media::voice::to_wav(&bytes) else { return std::ptr::null_mut() };
        zeroize::Zeroizing::new(wav).as_slice().into()
    } else {
        bytes.as_slice().into()
    };
    // SAFETY: см. выше.
    unsafe { *out_len = boxed.len() as u64 };
    Box::into_raw(boxed) as *mut u8
}

/// Освобождает байты от [`opal_media`], предварительно затирая их.
///
/// # Safety
/// `ptr`/`len` — ровно то, что вернул `opal_media`, и только один раз.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn opal_free_bytes(ptr: *mut u8, len: u64) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: буфер создан Box::into_raw в opal_media с этой длиной.
    let mut boxed = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len as usize)) };
    zero(&mut boxed);
}

fn zero(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: запись в свой же буфер; volatile — чтобы компилятор не выкинул затирание.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

/// Следующее событие движка или NULL, если за `timeout_ms` ничего не случилось.
#[unsafe(no_mangle)]
pub extern "C" fn opal_next_event(handle: u64, timeout_ms: u32) -> *mut c_char {
    let Some(app) = app(handle) else { return out(json!({ "type": "stopped" })) };
    let Ok(mut rx) = app.events.lock() else { return std::ptr::null_mut() };
    let wait = Duration::from_millis(u64::from(timeout_ms));
    match app.rt.block_on(async { tokio::time::timeout(wait, rx.recv()).await }) {
        Ok(Ok(e)) => out(event(&e)),
        // Интерфейс не успевал читать — пропущенное он перечитает из движка.
        Ok(Err(broadcast::error::RecvError::Lagged(_))) => out(json!({ "type": "resync" })),
        Ok(Err(broadcast::error::RecvError::Closed)) => out(json!({ "type": "stopped" })),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Останавливает движок и закрывает хранилище.
#[unsafe(no_mangle)]
pub extern "C" fn opal_close(handle: u64) {
    let removed = APPS.lock().ok().and_then(|mut m| m.as_mut().and_then(|m| m.remove(&handle)));
    if let Some(app) = removed {
        let engine = app.engine.write().ok().and_then(|mut g| g.take());
        if let Some(engine) = engine {
            let _ = app.rt.block_on(engine.shutdown());
        }
    }
}

/// Освобождает строку, которую вернул Опал.
///
/// # Safety
/// `s` — NULL или строка, полученная от функций Опала, и только один раз.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn opal_free(s: *mut c_char) {
    if !s.is_null() {
        // SAFETY: строка создана CString::into_raw в этой библиотеке.
        drop(unsafe { CString::from_raw(s) });
    }
}
