//! Хранилище Опала на устройстве: личность, контакты, ожидающие приглашения,
//! переписка, настройки.
//!
//! Файл — обычный SQLite, но **каждая запись зашифрована** XChaCha20-Poly1305 и
//! привязана к своему месту (AAD), а вместо идентификаторов лежат HMAC-метки.
//! Укравший файл без ключей видит только количество строк в таблицах — ни имён,
//! ни текста, ни времени, ни того, какие сообщения к какому контакту относятся,
//! ни локальных идентификаторов, ни идентификаторов событий на релеях (по ним можно было бы доказать, что
//! именно это устройство получило конкретные пакеты).
//!
//! Почему не SQLCipher: ему нужен OpenSSL, а сборка OpenSSL из исходников под
//! Windows и Android тянет Perl, make и сотни тысяч строк C. Здесь — только Rust,
//! одинаково для всех платформ (docs/ARCHITECTURE.md, раздел 8).
//!
//! Ключи: см. [`keys`]. Ключ устройства даёт приложение (Android Keystore, Windows
//! DPAPI, позже iOS Keychain), PIN — пользователь.

mod codec;
mod device;
pub mod error;
mod group;
mod keys;

use std::path::{Path, PathBuf};

use opal_core::{Conversation, Identity, PendingInvite};
use rusqlite::{params, Connection, OptionalExtension};
use zeroize::Zeroizing;

use crate::codec::{Reader, Writer};
pub use crate::error::{Result, StoreError};
pub use crate::device::{ContactStub, OwnDevice, OwnDevices, PeerDevice};
pub use crate::group::{Group, GroupInvite, Member};
use crate::keys::{kek, open, random, seal, Keys};
pub use crate::keys::KdfParams;

const FORMAT: &[u8] = b"opal-store/1";
const MASTER_AAD: &[u8] = b"opal/v1/store/master";
const DURESS_AAD: &[u8] = b"opal/v1/store/duress";
const DURESS_MARK: &[u8] = b"duress";
/// Длина записи «PIN под принуждением»: nonce + метка + тег. Без такого PIN там
/// случайные байты той же длины — по файлу не понять, задан ли он.
const DURESS_LEN: usize = 24 + 6 + 16;
/// Сколько последних обработанных событий помнить (защита от повторной обработки).
const SEEN_LIMIT: i64 = 20_000;

const KIND_IDENTITY: u8 = 1;
const KIND_CONTACT: u8 = 2;
const KIND_PENDING: u8 = 3;
const KIND_SETTING: u8 = 4;
const KIND_OUTBOX: u8 = 5;
/// Чей файл: `(контакт, номер сообщения, число частей)` или «стёрт» — по метке файла.
const KIND_MEDIA: u8 = 6;

const SCHEMA: &str = "
    CREATE TABLE meta (k TEXT PRIMARY KEY, v BLOB NOT NULL);
    CREATE TABLE records (kind INTEGER NOT NULL, id BLOB NOT NULL, v BLOB NOT NULL, PRIMARY KEY (kind, id)) WITHOUT ROWID;
    CREATE TABLE messages (seq INTEGER PRIMARY KEY AUTOINCREMENT, chat BLOB NOT NULL, v BLOB NOT NULL);
    CREATE INDEX messages_chat ON messages (chat, seq);
    CREATE TABLE seen (n INTEGER PRIMARY KEY AUTOINCREMENT, tag BLOB NOT NULL UNIQUE);
";

/// Части фото и видео. Отдельно от сообщений: видео — это сотни частей, и они
/// приходят раньше или позже самого сообщения. Метки вместо идентификаторов, как везде.
const PARTS_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS parts (id BLOB PRIMARY KEY, chat BLOB NOT NULL, media BLOB NOT NULL, v BLOB NOT NULL) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS parts_media ON parts (media);
    CREATE INDEX IF NOT EXISTS parts_chat ON parts (chat);
";

/// Сколько байт файла в одной части: ровно самая большая корзина дополнения.
pub const MEDIA_CHUNK: u32 = opal_core::padding::max_payload() as u32;

/// Идентификатор контакта: 16 случайных байт, только на этом устройстве.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContactId(pub [u8; 16]);

impl ContactId {
    pub fn random() -> Self {
        Self(random())
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        if s.len() != 32 || !s.is_ascii() {
            return None;
        }
        let mut out = [0u8; 16];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Self(out))
    }
}

/// Контакт и разговор с ним.
pub struct Contact {
    pub id: ContactId,
    /// Имя, которое дал пользователь. Собеседник его не видит.
    pub name: String,
    /// Где я читаю сообщения собеседника (сначала — релеи из приглашения).
    pub relays: Vec<String>,
    /// Где читает собеседник — туда я пишу. Меняется, когда он сообщает новый
    /// список (служебное сообщение); у старых записей — тот же, что `relays`.
    pub peer_relays: Vec<String>,
    pub added_at: u64,
    /// До какого момента входящие уже забраны с релеев (для подписки после перезапуска).
    pub synced_until: u64,
    /// Исчезающие сообщения: через сколько секунд стирать (0 — не стирать).
    /// Общий для пары: меняется служебным сообщением, которое видят оба.
    pub timer: u32,
    /// Сессия с устройством собеседника, от которого контакт появился у меня.
    pub conversation: Conversation,
    /// Ключ человека-собеседника (его главного устройства): по нему код безопасности.
    pub peer: [u8; 32],
    /// Собеседник умеет несколько устройств (прислал «умею»): можно слать тело на несколько.
    pub multi: bool,
    /// Другие устройства собеседника, с каждым — своя сессия.
    pub devices: Vec<PeerDevice>,
    /// Прежний секрет пары (после отвязки устройства) и до какого момента его слушать.
    pub previous: Option<([u8; 32], u64)>,
}

impl Contact {
    /// Новый контакт из первой сессии: собеседник — владелец этого устройства.
    pub fn new(id: ContactId, name: String, relays: Vec<String>, added_at: u64, conversation: Conversation) -> Self {
        let peer = conversation.peer_identity();
        Self {
            id,
            name,
            peer_relays: relays.clone(),
            relays,
            added_at,
            synced_until: added_at,
            timer: 0,
            conversation,
            peer,
            multi: false,
            devices: Vec::new(),
            previous: None,
        }
    }

    /// Моя сессия с устройством собеседника `device`.
    pub fn session(&mut self, device: &[u8; 32]) -> Option<&mut Conversation> {
        if self.conversation.peer_identity() == *device {
            return Some(&mut self.conversation);
        }
        self.devices.iter_mut().find(|d| d.identity == *device).map(|d| &mut d.conversation)
    }
}

/// Чья переписка: контакт или группа. Вместе с исходящим сохраняется и она —
/// у контакта продвинулась сессия Olm, у группы — храповик отправителя.
#[derive(Clone, Copy)]
pub enum Chat<'a> {
    Contact(&'a Contact),
    Group(&'a Group),
}

impl Chat<'_> {
    pub fn id(&self) -> ContactId {
        match self {
            Chat::Contact(c) => c.id,
            Chat::Group(g) => g.id,
        }
    }
}

/// Приглашение, которое пользователь показал и ждёт ответа.
pub struct PendingRecord {
    /// Под этим идентификатором появится контакт, когда придёт первое сообщение.
    pub id: ContactId,
    pub name: String,
    pub relays: Vec<String>,
    pub created_at: u64,
    pub invite: PendingInvite,
}

/// Состояние сообщения.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Исходящее, ещё ни один релей не принял.
    Sending,
    /// Исходящее, принято хотя бы одним релеем.
    Sent,
    /// Исходящее, отправить не удалось.
    Failed,
    /// Входящее.
    Received,
}

impl Delivery {
    fn code(self) -> u8 {
        match self {
            Delivery::Sending => 0,
            Delivery::Sent => 1,
            Delivery::Failed => 2,
            Delivery::Received => 3,
        }
    }
    fn from_code(c: u8) -> Result<Self> {
        Ok(match c {
            0 => Delivery::Sending,
            1 => Delivery::Sent,
            2 => Delivery::Failed,
            3 => Delivery::Received,
            _ => return Err(StoreError::Corrupt),
        })
    }
}

/// Фото, видео или файл (документ, архив — что угодно, с именем).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
    File,
    /// Голосовое: IMA ADPCM (см. `opal_media::voice`).
    Voice,
}

impl MediaKind {
    pub fn code(self) -> u8 {
        match self {
            MediaKind::Photo => 1,
            MediaKind::Video => 2,
            MediaKind::File => 3,
            MediaKind::Voice => 4,
        }
    }
    pub fn from_code(c: u8) -> Option<Self> {
        match c {
            1 => Some(MediaKind::Photo),
            2 => Some(MediaKind::Video),
            3 => Some(MediaKind::File),
            4 => Some(MediaKind::Voice),
            _ => None,
        }
    }
}

/// Вложение сообщения. Сам файл — в частях ([`Store::parts`]), зашифрованных
/// ключом `key`: так их шифрует отправитель, так они и лежат у обоих.
#[derive(Clone, PartialEq, Eq)]
pub struct MediaInfo {
    /// Случайный идентификатор файла (один и тот же у отправителя и получателя).
    pub id: [u8; 16],
    pub key: [u8; 32],
    pub kind: MediaKind,
    /// Размер файла, байт.
    pub size: u32,
    pub width: u32,
    pub height: u32,
    /// Длительность видео, мс (у фото 0).
    pub duration_ms: u32,
    /// Миниатюра JPEG (у фото — крошечная, у видео — обложка).
    pub thumb: Vec<u8>,
    /// Имя файла (у фото и видео пустое).
    pub name: String,
}

impl MediaInfo {
    /// Из скольких частей состоит файл.
    pub fn chunks(&self) -> u32 {
        self.size.div_ceil(MEDIA_CHUNK)
    }
}

impl std::fmt::Debug for MediaInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaInfo").field("kind", &self.kind).field("size", &self.size).finish_non_exhaustive()
    }
}

/// Кому принадлежит файл с данной меткой.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaOwner {
    Message { contact: ContactId, seq: i64, chunks: u32 },
    /// Сообщение стёрто (истекло): опоздавшие части не сохраняются.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Порядковый номер на этом устройстве.
    pub seq: i64,
    pub contact: ContactId,
    pub outgoing: bool,
    /// Unix-время (отправки — для исходящих, получения — для входящих).
    pub at: u64,
    pub state: Delivery,
    pub text: String,
    /// Когда сообщение сотрётся (Unix-время, 0 — никогда).
    pub expires_at: u64,
    /// Служебное «таймер исчезающих сообщений стал N секунд» (текст пустой).
    pub timer: Option<u32>,
    /// Фото или видео; текст тогда — подпись.
    pub media: Option<MediaInfo>,
    /// Идентификатор события Nostr, которым сообщение пришло или ушло. Он один
    /// и тот же у обоих собеседников — по нему «удалить у всех» находит сообщение
    /// на другой стороне. У сообщений старых версий его нет.
    pub event_id: Option<[u8; 32]>,
    /// Ответ на сообщение: на какое и короткая цитата из него.
    pub reply: Option<Reply>,
    /// Автор поправил текст после отправки.
    pub edited: bool,
    /// В группе: кто написал (ключ личности участника). В переписке пары — нет.
    pub author: Option<[u8; 32]>,
    /// Реакции: по одной от человека.
    pub reactions: Vec<Reaction>,
}

/// Реакция на сообщение.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaction {
    /// Кто (ключ человека: в паре — собеседник или я, в группе — участник).
    pub who: [u8; 32],
    /// Моя (с любого моего устройства).
    pub mine: bool,
    pub emoji: String,
}

/// Больше реакций на одно сообщение не храним (в группе до 50 человек).
const MAX_REACTIONS: usize = 50;

/// На какое сообщение ответ. Цитата хранится тут же: исходное могло исчезнуть.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// Событие исходного сообщения (у обоих собеседников одно и то же).
    pub event: [u8; 32],
    /// Исходное сообщение — моё (с точки зрения этого устройства).
    pub mine: bool,
    /// Начало его текста (или подпись «Фото», «Файл»… — решает интерфейс).
    pub quote: String,
    /// В группе: автор исходного сообщения (если оно чужое и нашлось).
    pub author: Option<[u8; 32]>,
}

/// Что стёрто [`Store::delete_message`].
#[derive(Debug, Clone)]
pub struct Erased {
    pub message: Message,
    /// Само сообщение ещё не уходило (лежало в очереди) — собеседник о нём не знает.
    pub never_sent: bool,
    /// В очереди оставались части файла: у собеседника он недогружен.
    pub parts_pending: bool,
}

/// Срок жизни и вид нового сообщения.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageMeta {
    /// Когда стереть (0 — никогда).
    pub expires_at: u64,
    /// `Some(n)` — служебное сообщение о смене таймера на `n` секунд.
    pub timer: Option<u32>,
    pub media: Option<MediaInfo>,
    /// Для исходящих — идентификатор их события (у входящих берётся из события само).
    pub event_id: Option<[u8; 32]>,
    pub reply: Option<Reply>,
    /// Автор входящего сообщения группы.
    pub author: Option<[u8; 32]>,
}

/// Событие в очереди отправки.
#[derive(Debug, Clone)]
pub struct Outgoing {
    /// Номер сообщения, к которому относится.
    pub seq: i64,
    /// Часть сообщения: 0 — само сообщение, 1… — части фото или видео.
    pub part: u32,
    /// Сколько всего событий у сообщения (у текста 1).
    pub parts: u32,
    /// Когда сообщение написано: слишком старые перестают отправляться.
    pub at: u64,
    /// Готовое событие Nostr (JSON).
    pub event_json: String,
}

pub struct Store {
    conn: Connection,
    keys: Keys,
    path: PathBuf,
}

fn meta(conn: &Connection, k: &str) -> Result<Option<Vec<u8>>> {
    Ok(conn.query_row("SELECT v FROM meta WHERE k = ?1", [k], |r| r.get(0)).optional()?)
}

fn has_schema(conn: &Connection) -> Result<bool> {
    let n: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'meta'", [], |r| r.get(0))?;
    Ok(n > 0)
}

fn connect(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    // Удалённое затирается нулями, временные таблицы — только в памяти.
    conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA temp_store = MEMORY;")?;
    Ok(conn)
}

/// Подходит ли PIN как PIN под принуждением.
fn is_duress(conn: &Connection, device_key: &[u8; 32], pin: &str, kdf: KdfParams) -> Result<bool> {
    let salt: [u8; 16] = match meta(conn, "duress_salt")?.and_then(|s| s.try_into().ok()) {
        Some(s) => s,
        None => random(),
    };
    let blob = meta(conn, "duress")?.unwrap_or_default();
    let k = kek(device_key, Some(pin), &salt, kdf)?;
    Ok(open(&k, DURESS_AAD, &blob).is_ok_and(|m| m.as_slice() == DURESS_MARK))
}

fn remove_files(path: &Path) -> Result<()> {
    let mut ok = true;
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut p = path.to_path_buf().into_os_string();
        p.push(suffix);
        let p = PathBuf::from(p);
        if p.exists() && std::fs::remove_file(&p).is_err() {
            ok = false;
        }
    }
    if ok {
        Ok(())
    } else {
        Err(StoreError::Corrupt)
    }
}

fn record_aad(kind: u8, id: &[u8]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(1 + id.len());
    aad.push(kind);
    aad.extend_from_slice(id);
    aad
}

fn message_aad(chat: &[u8; 16]) -> Vec<u8> {
    let mut aad = b"msg".to_vec();
    aad.extend_from_slice(chat);
    aad
}

fn outbox_id(keys: &Keys, seq: i64, part: u32) -> [u8; 16] {
    if part == 0 {
        // Как было до частей: старые записи очереди остаются на своих местах.
        keys.tag(b"outbox", &seq.to_be_bytes())
    } else {
        let mut v = seq.to_be_bytes().to_vec();
        v.extend_from_slice(&part.to_be_bytes());
        keys.tag(b"outbox", &v)
    }
}

fn part_id(keys: &Keys, media: &[u8; 16], index: u32) -> [u8; 16] {
    let mut v = media.to_vec();
    v.extend_from_slice(&index.to_be_bytes());
    keys.tag(b"part", &v)
}

fn part_aad(id: &[u8; 16]) -> Vec<u8> {
    let mut aad = b"part".to_vec();
    aad.extend_from_slice(id);
    aad
}

fn write_relays(w: &mut Writer, relays: &[String]) {
    w.u8(relays.len().min(u8::MAX as usize) as u8);
    for r in relays.iter().take(u8::MAX as usize) {
        w.str(r);
    }
}

fn read_relays(r: &mut Reader) -> Result<Vec<String>> {
    let n = r.u8()?;
    (0..n).map(|_| r.string()).collect()
}

impl Store {
    /// Есть ли уже хранилище по этому пути.
    pub fn exists(path: &Path) -> bool {
        path.exists() && Connection::open(path).ok().is_some_and(|c| has_schema(&c).unwrap_or(false))
    }

    /// Задан ли PIN — нужно приложению, чтобы решить, показывать ли экран PIN.
    pub fn has_pin(path: &Path) -> Result<bool> {
        if !path.exists() {
            return Err(StoreError::NotFound);
        }
        let conn = connect(path)?;
        Ok(meta(&conn, "pin")?.as_deref() == Some(&[1]))
    }

    /// Создаёт новое хранилище (первый запуск).
    pub fn create(path: &Path, device_key: &[u8; 32], pin: Option<&str>, kdf: KdfParams) -> Result<Self> {
        let mut conn = connect(path)?;
        if has_schema(&conn)? {
            return Err(StoreError::AlreadyExists);
        }
        let salt: [u8; 16] = random();
        let master = Zeroizing::new(random::<32>());
        let kek = kek(device_key, pin, &salt, kdf)?;
        let tx = conn.transaction()?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(PARTS_SCHEMA)?;
        for (k, v) in [
            ("format", FORMAT.to_vec()),
            ("salt", salt.to_vec()),
            ("kdf", kdf.to_bytes().to_vec()),
            ("pin", vec![u8::from(pin.is_some())]),
            ("master", seal(&kek, MASTER_AAD, master.as_ref())),
            ("duress_salt", random::<16>().to_vec()),
            ("duress", random::<DURESS_LEN>().to_vec()),
        ] {
            tx.execute("INSERT INTO meta (k, v) VALUES (?1, ?2)", params![k, v])?;
        }
        tx.commit()?;
        Ok(Self { conn, keys: Keys::derive(&master), path: path.to_path_buf() })
    }

    /// Открывает хранилище. Неверный PIN и неверный ключ устройства неразличимы.
    pub fn open(path: &Path, device_key: &[u8; 32], pin: Option<&str>) -> Result<Self> {
        if !path.exists() {
            return Err(StoreError::NotFound);
        }
        let conn = connect(path)?;
        if !has_schema(&conn)? || meta(&conn, "format")?.as_deref() != Some(FORMAT) {
            return Err(StoreError::Corrupt);
        }
        let salt: [u8; 16] = meta(&conn, "salt")?.and_then(|s| s.try_into().ok()).ok_or(StoreError::Corrupt)?;
        let kdf = KdfParams::from_bytes(&meta(&conn, "kdf")?.ok_or(StoreError::Corrupt)?)?;
        let wrapped = meta(&conn, "master")?.ok_or(StoreError::Corrupt)?;
        let kek = kek(device_key, pin, &salt, kdf)?;
        let opened = open(&kek, MASTER_AAD, &wrapped);
        // PIN под принуждением проверяется всегда, даже если подошёл обычный: время
        // открытия не должно выдавать, есть ли он.
        let duress = match pin {
            Some(pin) => is_duress(&conn, device_key, pin, kdf)?,
            None => false,
        };
        let master = match opened {
            Ok(m) => m,
            Err(_) if duress => return Err(StoreError::Duress),
            Err(_) => return Err(StoreError::WrongKey),
        };
        let master: Zeroizing<[u8; 32]> = Zeroizing::new(master.as_slice().try_into().map_err(|_| StoreError::Corrupt)?);
        // Хранилища до появления фото и видео.
        conn.execute_batch(PARTS_SCHEMA)?;
        // Хранилища до появления этой функции: дописываем случайную заглушку.
        if meta(&conn, "duress")?.is_none() {
            conn.execute("INSERT INTO meta (k, v) VALUES ('duress_salt', ?1)", [random::<16>().to_vec()])?;
            conn.execute("INSERT INTO meta (k, v) VALUES ('duress', ?1)", [random::<DURESS_LEN>().to_vec()])?;
        }
        Ok(Self { conn, keys: Keys::derive(&master), path: path.to_path_buf() })
    }

    /// Ставит (или убирает — `None`) PIN под принуждением. Нужен обычный PIN:
    /// без PIN хранилище открывается само, и второй PIN не имеет смысла.
    pub fn set_duress_pin(&mut self, device_key: &[u8; 32], pin: &str, duress: Option<&str>) -> Result<()> {
        let salt: [u8; 16] = meta(&self.conn, "salt")?.and_then(|s| s.try_into().ok()).ok_or(StoreError::Corrupt)?;
        let kdf = KdfParams::from_bytes(&meta(&self.conn, "kdf")?.ok_or(StoreError::Corrupt)?)?;
        let wrapped = meta(&self.conn, "master")?.ok_or(StoreError::Corrupt)?;
        if meta(&self.conn, "pin")?.as_deref() != Some(&[1]) {
            return Err(StoreError::WrongKey);
        }
        open(&*kek(device_key, Some(pin), &salt, kdf)?, MASTER_AAD, &wrapped).map_err(|_| StoreError::WrongKey)?;
        if duress == Some(pin) {
            return Err(StoreError::DuressSameAsPin);
        }
        let duress_salt: [u8; 16] = random();
        let blob = match duress {
            Some(d) => seal(&*kek(device_key, Some(d), &duress_salt, kdf)?, DURESS_AAD, DURESS_MARK),
            None => random::<DURESS_LEN>().to_vec(),
        };
        let tx = self.conn.transaction()?;
        tx.execute("INSERT INTO meta (k, v) VALUES ('duress_salt', ?1) ON CONFLICT (k) DO UPDATE SET v = excluded.v", [duress_salt.to_vec()])?;
        tx.execute("INSERT INTO meta (k, v) VALUES ('duress', ?1) ON CONFLICT (k) DO UPDATE SET v = excluded.v", [blob])?;
        tx.commit()?;
        Ok(())
    }

    /// Уничтожает хранилище по пути, не открывая его (для PIN под принуждением):
    /// мастер-ключ затирается, файлы удаляются.
    pub fn destroy(path: &Path) -> Result<()> {
        Self::destroy_key(path)?;
        remove_files(path)
    }

    /// Только затирает ключи в файле хранилища (мастер-ключ и PIN под
    /// принуждением), не удаляя файл, — для уничтожения снаружи (opal-wipe.exe),
    /// пока Опал, может быть, ещё открыт. Файла нет — нечего и затирать.
    pub fn destroy_key(path: &Path) -> Result<()> {
        if !path.is_file() {
            return Ok(());
        }
        let conn = connect(path)?;
        // Открытый Опал может держать запись: ждём его, а не падаем сразу.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let tx = conn.unchecked_transaction()?;
        tx.execute("UPDATE meta SET v = ?1 WHERE k = 'master'", [random::<72>().to_vec()])?;
        tx.execute("UPDATE meta SET v = ?1 WHERE k = 'duress'", [random::<DURESS_LEN>().to_vec()])?;
        tx.commit()?;
        Ok(())
    }

    /// Ставит, меняет или убирает PIN. Перешифровывается только мастер-ключ.
    pub fn change_pin(&mut self, device_key: &[u8; 32], old_pin: Option<&str>, new_pin: Option<&str>) -> Result<()> {
        let salt: [u8; 16] = meta(&self.conn, "salt")?.and_then(|s| s.try_into().ok()).ok_or(StoreError::Corrupt)?;
        let kdf = KdfParams::from_bytes(&meta(&self.conn, "kdf")?.ok_or(StoreError::Corrupt)?)?;
        let wrapped = meta(&self.conn, "master")?.ok_or(StoreError::Corrupt)?;
        // Старый PIN проверяется заново: открытое приложение не даёт сменить PIN без него.
        let master = open(&*kek(device_key, old_pin, &salt, kdf)?, MASTER_AAD, &wrapped).map_err(|_| StoreError::WrongKey)?;
        let new_salt: [u8; 16] = random();
        let rewrapped = seal(&*kek(device_key, new_pin, &new_salt, kdf)?, MASTER_AAD, &master);
        let tx = self.conn.transaction()?;
        tx.execute("UPDATE meta SET v = ?1 WHERE k = 'salt'", [new_salt.to_vec()])?;
        tx.execute("UPDATE meta SET v = ?1 WHERE k = 'master'", [rewrapped])?;
        tx.execute("UPDATE meta SET v = ?1 WHERE k = 'pin'", [vec![u8::from(new_pin.is_some())]])?;
        tx.commit()?;
        Ok(())
    }

    /// Быстрое уничтожение: мастер-ключ затирается случайными байтами (после этого
    /// данные не расшифровать даже с PIN и ключом устройства), затем файл удаляется.
    /// На флеш-памяти удаление файла не гарантирует стирания — поэтому главное здесь
    /// именно затирание ключа.
    pub fn wipe(self) -> Result<()> {
        let junk = random::<72>().to_vec();
        self.conn.execute("UPDATE meta SET v = ?1 WHERE k = 'master'", [junk])?;
        let Store { conn, path, .. } = self;
        drop(conn);
        remove_files(&path)
    }

    /// Чтение и запись поверх соединения или открытой транзакции.
    fn db(&self) -> Db<'_> {
        Db { conn: &self.conn, keys: &self.keys }
    }

    // --- Личность ---

    /// Сохраняет личность. Вызывать после каждого изменения: создание приглашения
    /// и приём ответа меняют одноразовые ключи аккаунта.
    pub fn save_identity(&self, identity: &Identity) -> Result<()> {
        self.db().save_identity(identity)
    }

    pub fn load_identity(&self) -> Result<Option<Identity>> {
        let Some(plain) = self.db().get(KIND_IDENTITY, b"")? else { return Ok(None) };
        let text = std::str::from_utf8(&plain).map_err(|_| StoreError::Corrupt)?;
        Ok(Some(Identity::from_encrypted(text, &self.keys.pickle)?))
    }

    // --- Контакты ---

    /// Сохраняет контакт целиком. Вызывать после каждого `encrypt`/`decrypt` разговора.
    pub fn put_contact(&self, c: &Contact) -> Result<()> {
        self.db().put_contact(c)
    }

    fn decode_contact(&self, plain: &[u8]) -> Result<Contact> {
        let (mut r, version) = Reader::any(plain, &[1, 2, 3, 4])?;
        let id = ContactId(r.array()?);
        let name = r.string()?;
        let added_at = r.u64()?;
        let synced_until = r.u64()?;
        // Версия 2 — с таймером исчезающих сообщений.
        let timer = if version >= 2 { r.u32()? } else { 0 };
        let relays = read_relays(&mut r)?;
        // Версия 3 — со списком релеев собеседника.
        let peer_relays = if version >= 3 { read_relays(&mut r)? } else { relays.clone() };
        let conversation = Conversation::import(r.bytes()?, &self.keys.pickle)?;
        // Версия 4 — несколько устройств: ключ человека, «умею», другие устройства.
        let (peer, multi, devices, previous) = if version >= 4 {
            let peer = r.array()?;
            let multi = r.u8()? == 1;
            let n = r.u8()? as usize;
            let mut devices = Vec::with_capacity(n);
            for _ in 0..n {
                let identity = r.array()?;
                devices.push(PeerDevice { identity, conversation: Conversation::import(r.bytes()?, &self.keys.pickle)? });
            }
            let previous = match r.u8()? {
                1 => Some((r.array()?, r.u64()?)),
                _ => None,
            };
            (peer, multi, devices, previous)
        } else {
            (conversation.peer_identity(), false, Vec::new(), None)
        };
        r.end()?;
        Ok(Contact { id, name, relays, peer_relays, added_at, synced_until, timer, conversation, peer, multi, devices, previous })
    }

    pub fn contact(&self, id: ContactId) -> Result<Option<Contact>> {
        self.db().get(KIND_CONTACT, &self.keys.tag(b"contact", &id.0))?.map(|p| self.decode_contact(&p)).transpose()
    }

    /// Все контакты, по времени добавления.
    pub fn contacts(&self) -> Result<Vec<Contact>> {
        let mut out = self
            .db()
            .all(KIND_CONTACT)?
            .into_iter()
            .map(|(_, p)| self.decode_contact(&p))
            .collect::<Result<Vec<_>>>()?;
        out.sort_by_key(|c| (c.added_at, c.id));
        Ok(out)
    }

    /// Удаляет контакт вместе со всей перепиской.
    pub fn delete_contact(&mut self, id: ContactId) -> Result<()> {
        let chat = self.keys.tag(b"chat", &id.0);
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![KIND_CONTACT, self.keys.tag(b"contact", &id.0).to_vec()])?;
        tx.execute("DELETE FROM messages WHERE chat = ?1", [chat.to_vec()])?;
        tx.execute("DELETE FROM parts WHERE chat = ?1", [chat.to_vec()])?;
        {
            let db = Db { conn: &tx, keys: &self.keys };
            for (row, plain) in db.all(KIND_MEDIA)? {
                if plain.get(1..17) == Some(&id.0[..]) {
                    tx.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![KIND_MEDIA, row])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    // --- Ожидающие приглашения ---

    pub fn put_pending(&self, p: &PendingRecord) -> Result<()> {
        let mut w = Writer::new(1);
        w.raw(&p.id.0).str(&p.name).u64(p.created_at);
        write_relays(&mut w, &p.relays);
        w.bytes(&p.invite.export());
        self.db().put(KIND_PENDING, &self.keys.tag(b"pending", &p.id.0), &w.finish())
    }

    pub fn pending_invites(&self) -> Result<Vec<PendingRecord>> {
        let mut out = Vec::new();
        for (_, plain) in self.db().all(KIND_PENDING)? {
            let mut r = Reader::new(&plain, 1)?;
            let id = ContactId(r.array()?);
            let name = r.string()?;
            let created_at = r.u64()?;
            let relays = read_relays(&mut r)?;
            let invite = PendingInvite::import(r.bytes()?)?;
            r.end()?;
            out.push(PendingRecord { id, name, relays, created_at, invite });
        }
        out.sort_by_key(|p| (p.created_at, p.id));
        Ok(out)
    }

    pub fn delete_pending(&self, id: ContactId) -> Result<()> {
        self.conn.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![KIND_PENDING, self.keys.tag(b"pending", &id.0).to_vec()])?;
        Ok(())
    }

    /// Приглашение принято: контакт появляется вместе с первым сообщением,
    /// ожидание исчезает, личность сохраняется (одноразовый ключ израсходован).
    /// Одной транзакцией: сбой посередине не оставит половину.
    pub fn complete_pending(&mut self, contact: &Contact, identity: &Identity, event_id: &[u8; 32], at: u64, text: &str) -> Result<Message> {
        let tx = self.conn.transaction()?;
        let msg = {
            let db = Db { conn: &tx, keys: &self.keys };
            db.put_contact(contact)?;
            db.save_identity(identity)?;
            tx.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![KIND_PENDING, self.keys.tag(b"pending", &contact.id.0).to_vec()])?;
            db.mark_seen(event_id)?;
            db.add_message(contact.id, false, at, Delivery::Received, text, MessageMeta { event_id: Some(*event_id), ..Default::default() })?
        };
        tx.commit()?;
        Ok(msg)
    }

    // --- Приём и отправка (атомарно с сохранением Olm-сессии) ---

    /// Входящее расшифровано: сессия продвинулась — сохраняем её, сообщение и отметку
    /// о событии одной транзакцией. Иначе сбой между шагами потерял бы сообщение
    /// навсегда: Olm второй раз то же сообщение не расшифрует.
    pub fn record_incoming(&mut self, contact: &Contact, event_id: &[u8; 32], at: u64, text: &str) -> Result<Message> {
        self.record_incoming_with(contact, event_id, at, text, MessageMeta::default())
    }

    /// То же, со сроком жизни или как служебное сообщение о таймере.
    pub fn record_incoming_with(&mut self, contact: &Contact, event_id: &[u8; 32], at: u64, text: &str, meta: MessageMeta) -> Result<Message> {
        let tx = self.conn.transaction()?;
        let msg = {
            let db = Db { conn: &tx, keys: &self.keys };
            db.put_contact(contact)?;
            db.mark_seen(event_id)?;
            let meta = MessageMeta { event_id: Some(*event_id), ..meta };
            let msg = db.add_message(contact.id, false, at, Delivery::Received, text, meta)?;
            db.own_media(&msg)?;
            msg
        };
        tx.commit()?;
        Ok(msg)
    }

    /// Исходящее зашифровано: сохраняем сессию, сообщение («отправляется») и готовое
    /// событие в очередь отправки. Повторно отправляется то же самое событие —
    /// с тем же идентификатором, — поэтому у получателя дублей не будет.
    pub fn record_outgoing(&mut self, contact: &Contact, at: u64, text: &str, event_json: &str) -> Result<Message> {
        self.record_outgoing_with(contact, at, text, event_json, MessageMeta::default())
    }

    /// То же, со сроком жизни или как служебное сообщение о таймере.
    pub fn record_outgoing_with(&mut self, contact: &Contact, at: u64, text: &str, event_json: &str, meta: MessageMeta) -> Result<Message> {
        self.record_outgoing_in(Chat::Contact(contact), at, text, event_json, meta)
    }

    /// То же для любой переписки (контакт или группа).
    pub fn record_outgoing_in(&mut self, chat: Chat, at: u64, text: &str, event_json: &str, meta: MessageMeta) -> Result<Message> {
        let tx = self.conn.transaction()?;
        let msg = {
            let db = Db { conn: &tx, keys: &self.keys };
            db.put_chat(chat)?;
            let msg = db.add_message(chat.id(), true, at, Delivery::Sending, text, meta)?;
            db.put_outbox(chat.id(), msg.seq, at, 0, 1, event_json)?;
            msg
        };
        tx.commit()?;
        Ok(msg)
    }

    /// Исходящее фото или видео: сообщение, его событие и события частей (`parts`:
    /// готовое событие Nostr и та же часть, зашифрованная ключом файла, — она
    /// остаётся у отправителя, чтобы он тоже видел файл). Всё — одной транзакцией.
    pub fn record_outgoing_media(
        &mut self,
        contact: &Contact,
        at: u64,
        text: &str,
        event_json: &str,
        parts: &[(String, Vec<u8>)],
        meta: MessageMeta,
    ) -> Result<Message> {
        self.record_outgoing_media_in(Chat::Contact(contact), at, text, event_json, parts, meta)
    }

    /// То же для любой переписки (контакт или группа).
    pub fn record_outgoing_media_in(
        &mut self,
        chat: Chat,
        at: u64,
        text: &str,
        event_json: &str,
        parts: &[(String, Vec<u8>)],
        meta: MessageMeta,
    ) -> Result<Message> {
        let id = chat.id();
        let media = meta.media.clone().ok_or(StoreError::Corrupt)?;
        if parts.len() != media.chunks() as usize {
            return Err(StoreError::Corrupt);
        }
        let total = parts.len() as u32 + 1;
        let tx = self.conn.transaction()?;
        let msg = {
            let db = Db { conn: &tx, keys: &self.keys };
            db.put_chat(chat)?;
            let msg = db.add_message(id, true, at, Delivery::Sending, text, meta)?;
            db.put_outbox(id, msg.seq, at, 0, total, event_json)?;
            for (i, (event, data)) in parts.iter().enumerate() {
                db.put_outbox(id, msg.seq, at, i as u32 + 1, total, event)?;
                db.put_part(id, &media.id, i as u32, data)?;
            }
            db.own_media(&msg)?;
            msg
        };
        tx.commit()?;
        Ok(msg)
    }

    /// Очередь отправки контакта, по порядку сообщений и частей.
    pub fn outbox(&self, contact: ContactId) -> Result<Vec<Outgoing>> {
        let mut out = Vec::new();
        for (_, plain) in self.db().all(KIND_OUTBOX)? {
            let (mut r, version) = Reader::any(&plain, &[1, 2])?;
            let owner = ContactId(r.array()?);
            let seq = i64::from_be_bytes(r.array()?);
            let at = r.u64()?;
            let (part, parts) = if version >= 2 { (r.u32()?, r.u32()?) } else { (0, 1) };
            let event_json = r.string()?;
            r.end()?;
            if owner == contact {
                out.push(Outgoing { seq, part, parts, at, event_json });
            }
        }
        out.sort_by_key(|o| (o.seq, o.part));
        Ok(out)
    }

    /// Одна часть отправлена (или брошена): событие уходит из очереди, а состояние
    /// сообщения меняется, только если задано (`Sent` — после последней части).
    pub fn outbox_part_done(&mut self, contact: ContactId, seq: i64, part: u32, state: Option<Delivery>) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let db = Db { conn: &tx, keys: &self.keys };
            if let Some(state) = state.filter(|_| seq >= 0) {
                db.set_delivery(contact, seq, state)?;
            }
            tx.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![KIND_OUTBOX, outbox_id(&self.keys, seq, part).to_vec()])?;
        }
        tx.commit()?;
        Ok(())
    }

    // --- Части фото и видео ---

    /// Сохраняет пришедшую часть. `false` — такая уже есть или файл стёрт.
    pub fn put_part(&self, contact: ContactId, media: &[u8; 16], index: u32, data: &[u8]) -> Result<bool> {
        if self.media_owner(media)? == Some(MediaOwner::Gone) {
            return Ok(false);
        }
        self.db().put_part(contact, media, index, data)
    }

    /// Сколько частей файла уже есть.
    pub fn part_count(&self, media: &[u8; 16]) -> Result<u32> {
        let tag = self.keys.tag(b"media", media);
        let n: i64 = self.conn.query_row("SELECT count(*) FROM parts WHERE media = ?1", [tag.to_vec()], |r| r.get(0))?;
        Ok(n as u32)
    }

    /// Все части по порядку или `None`, если какой-то ещё нет.
    pub fn parts(&self, media: &[u8; 16], count: u32) -> Result<Option<Vec<Zeroizing<Vec<u8>>>>> {
        let mut out = Vec::with_capacity(count as usize);
        for index in 0..count {
            let id = part_id(&self.keys, media, index);
            let v: Option<Vec<u8>> = self.conn.query_row("SELECT v FROM parts WHERE id = ?1", [id.to_vec()], |r| r.get(0)).optional()?;
            match v {
                Some(v) => out.push(open(&self.keys.records, &part_aad(&id), &v)?),
                None => return Ok(None),
            }
        }
        Ok(Some(out))
    }

    /// Одна часть файла (`None` — её нет).
    pub fn part(&self, media: &[u8; 16], index: u32) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let id = part_id(&self.keys, media, index);
        let v: Option<Vec<u8>> = self.conn.query_row("SELECT v FROM parts WHERE id = ?1", [id.to_vec()], |r| r.get(0)).optional()?;
        v.map(|v| open(&self.keys.records, &part_aad(&id), &v)).transpose()
    }

    /// Номера частей файла, которых ещё нет (не больше `limit`).
    pub fn missing_parts(&self, media: &[u8; 16], count: u32, limit: usize) -> Result<Vec<u32>> {
        let mut st = self.conn.prepare("SELECT 1 FROM parts WHERE id = ?1")?;
        let mut out = Vec::new();
        for index in 0..count {
            if out.len() >= limit {
                break;
            }
            if !st.exists([part_id(&self.keys, media, index).to_vec()])? {
                out.push(index);
            }
        }
        Ok(out)
    }

    /// Собеседник просит части заново (`items`: номер части в очереди и готовое
    /// событие). Одной транзакцией с сессией и отметкой о событии просьбы. Такие
    /// записи очереди — с `parts = 1`: ход отправки по ним не показывается.
    pub fn queue_resend(&mut self, contact: &Contact, command_event: &[u8; 32], seq: i64, at: u64, items: &[(u32, String)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let db = Db { conn: &tx, keys: &self.keys };
            db.put_contact(contact)?;
            db.mark_seen(command_event)?;
            for (part, event) in items {
                db.put_outbox(contact.id, seq, at, *part, 1, event)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Чей это файл (по его идентификатору из пакета).
    pub fn media_owner(&self, media: &[u8; 16]) -> Result<Option<MediaOwner>> {
        let Some(plain) = self.db().get(KIND_MEDIA, &self.keys.tag(b"media", media))? else { return Ok(None) };
        let mut r = Reader::new(&plain, 1)?;
        let contact = ContactId(r.array()?);
        let seq = i64::from_be_bytes(r.array()?);
        let chunks = r.u32()?;
        r.end()?;
        Ok(Some(if seq < 0 { MediaOwner::Gone } else { MediaOwner::Message { contact, seq, chunks } }))
    }

    /// Одно сообщение по номеру.
    pub fn message(&self, contact: ContactId, seq: i64) -> Result<Option<Message>> {
        let chat = self.keys.tag(b"chat", &contact.0);
        let v: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT v FROM messages WHERE seq = ?1 AND chat = ?2", params![seq, chat.to_vec()], |r| r.get(0))
            .optional()?;
        v.map(|v| self.db().decode_message(seq, &chat, &v)).transpose()
    }

    /// Отправка завершилась (`Sent` или `Failed`): событие уходит из очереди.
    pub fn outbox_done(&mut self, contact: ContactId, seq: i64, state: Delivery) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let db = Db { conn: &tx, keys: &self.keys };
            db.set_delivery(contact, seq, state)?;
            tx.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![KIND_OUTBOX, self.keys.tag(b"outbox", &seq.to_be_bytes()).to_vec()])?;
        }
        tx.commit()?;
        Ok(())
    }

    // --- Сообщения ---

    pub fn add_message(&self, contact: ContactId, outgoing: bool, at: u64, state: Delivery, text: &str) -> Result<Message> {
        self.db().add_message(contact, outgoing, at, state, text, MessageMeta::default())
    }

    /// Стирает истёкшие исчезающие сообщения (вместе с неотправленными событиями).
    /// Возвращает стёртые `(контакт, номер)` и время следующего истечения, если оно есть.
    ///
    /// Срок лежит внутри зашифрованной записи, поэтому здесь перебираются все
    /// сообщения. Движок зовёт это только тогда, когда что-то действительно истекло.
    pub fn expire(&mut self, now: u64) -> Result<(Vec<(ContactId, i64)>, Option<u64>)> {
        let mut gone = Vec::new();
        let mut gone_media = Vec::new();
        let mut next: Option<u64> = None;
        {
            let mut st = self.conn.prepare("SELECT seq, chat, v FROM messages")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?)))?;
            for row in rows {
                let (seq, chat, v) = row?;
                let Ok(chat) = <[u8; 16]>::try_from(&chat[..]) else { continue };
                let Ok(m) = self.db().decode_message(seq, &chat, &v) else { continue };
                if m.expires_at == 0 {
                    continue;
                }
                if m.expires_at <= now {
                    gone.push((m.contact, seq));
                    if let Some(media) = m.media {
                        gone_media.push((seq, media.id, media.chunks()));
                    }
                } else {
                    next = Some(next.map_or(m.expires_at, |n| n.min(m.expires_at)));
                }
            }
        }
        if !gone.is_empty() {
            let tx = self.conn.transaction()?;
            for (_, seq) in &gone {
                tx.execute("DELETE FROM messages WHERE seq = ?1", [seq])?;
                tx.execute(
                    "DELETE FROM records WHERE kind = ?1 AND id = ?2",
                    params![KIND_OUTBOX, self.keys.tag(b"outbox", &seq.to_be_bytes()).to_vec()],
                )?;
            }
            for (seq, media, chunks) in &gone_media {
                for part in 1..=*chunks {
                    tx.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![KIND_OUTBOX, outbox_id(&self.keys, *seq, part).to_vec()])?;
                }
                Db { conn: &tx, keys: &self.keys }.forget_media(media)?;
            }
            tx.commit()?;
        }
        Ok((gone, next))
    }

    /// Стирает одно сообщение: его запись, неотправленное из очереди и части файла.
    /// `None` — такого нет.
    pub fn delete_message(&mut self, contact: ContactId, seq: i64) -> Result<Option<Erased>> {
        let Some(message) = self.message(contact, seq)? else { return Ok(None) };
        let queued: Vec<u32> = self.outbox(contact)?.into_iter().filter(|o| o.seq == seq).map(|o| o.part).collect();
        let tx = self.conn.transaction()?;
        {
            let db = Db { conn: &tx, keys: &self.keys };
            db.erase(seq, &queued, message.media.as_ref())?;
        }
        tx.commit()?;
        Ok(Some(Erased { never_sent: queued.contains(&0), parts_pending: queued.iter().any(|p| *p > 0), message }))
    }

    /// Собеседник удалил у всех своё сообщение с событием `event_id`. Одной
    /// транзакцией: сессия (команда пришла через Olm), отметка о событии команды
    /// и само удаление. Возвращает номер стёртого сообщения.
    ///
    /// Если сообщения ещё нет (релеи отдают события вразнобой), его событие
    /// помечается обработанным — когда оно придёт, его пропустят, — а файл
    /// помечается стёртым, чтобы его части не легли.
    pub fn apply_remote_delete(
        &mut self,
        contact: &Contact,
        command_event: &[u8; 32],
        target: &[u8; 32],
        media: Option<&[u8; 16]>,
    ) -> Result<Option<i64>> {
        let found = self.find_by_event(contact.id, target, false)?;
        let queued: Vec<u32> = match &found {
            Some(m) => self.outbox(contact.id)?.into_iter().filter(|o| o.seq == m.seq).map(|o| o.part).collect(),
            None => Vec::new(),
        };
        let tx = self.conn.transaction()?;
        {
            let db = Db { conn: &tx, keys: &self.keys };
            db.put_contact(contact)?;
            db.mark_seen(command_event)?;
            match &found {
                Some(m) => db.erase(m.seq, &queued, m.media.as_ref())?,
                None => {
                    db.mark_seen(target)?;
                    if let Some(media) = media {
                        db.forget_media(media)?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(found.map(|m| m.seq))
    }

    /// Собеседник поправил своё сообщение (событие `target`). Чужое или
    /// неизвестное сообщение не трогаем. Возвращает поправленное.
    pub fn apply_remote_edit(&mut self, contact: &Contact, command_event: &[u8; 32], target: &[u8; 32], text: &str) -> Result<Option<Message>> {
        let found = self.find_by_event(contact.id, target, false)?;
        let tx = self.conn.transaction()?;
        let edited = {
            let db = Db { conn: &tx, keys: &self.keys };
            db.put_contact(contact)?;
            db.mark_seen(command_event)?;
            match found {
                Some(mut m) if m.timer.is_none() => {
                    m.text = text.to_string();
                    m.edited = true;
                    db.rewrite_message(&m)?;
                    Some(m)
                }
                _ => None,
            }
        };
        tx.commit()?;
        Ok(edited)
    }

    /// Я поправил своё сообщение: новый текст и служебное событие для собеседника.
    pub fn edit_outgoing(&mut self, contact: &Contact, seq: i64, text: &str, at: u64, event_json: &str) -> Result<Message> {
        self.edit_outgoing_in(Chat::Contact(contact), seq, text, at, event_json)
    }

    /// То же для любой переписки (контакт или группа).
    pub fn edit_outgoing_in(&mut self, chat: Chat, seq: i64, text: &str, at: u64, event_json: &str) -> Result<Message> {
        let id = chat.id();
        let mut n = [0u8; 8];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut n);
        let control = -((i64::from_be_bytes(n) & i64::MAX).max(2));
        let tx = self.conn.transaction()?;
        let msg = {
            let db = Db { conn: &tx, keys: &self.keys };
            let mut m = db.message(id, seq)?.ok_or(StoreError::NotFound)?;
            if !m.outgoing {
                return Err(StoreError::NotFound);
            }
            m.text = text.to_string();
            m.edited = true;
            db.put_chat(chat)?;
            db.rewrite_message(&m)?;
            db.put_outbox(id, control, at, 0, 1, event_json)?;
            m
        };
        tx.commit()?;
        Ok(msg)
    }

    /// Поиск по тексту переписки (без учёта регистра), новые первыми.
    pub fn search(&self, contact: ContactId, query: &str, limit: usize) -> Result<Vec<Message>> {
        let needle = query.to_lowercase();
        if needle.trim().is_empty() {
            return Ok(Vec::new());
        }
        let chat = self.keys.tag(b"chat", &contact.0);
        let mut st = self.conn.prepare("SELECT seq, v FROM messages WHERE chat = ?1 ORDER BY seq DESC")?;
        let rows = st.query_map([chat.to_vec()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, v) = row?;
            let m = self.db().decode_message(seq, &chat, &v)?;
            let name = m.media.as_ref().map_or(String::new(), |x| x.name.to_lowercase());
            if m.text.to_lowercase().contains(&needle) || name.contains(&needle) {
                out.push(m);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Сообщение переписки по идентификатору его события (`outgoing` — чьё).
    pub fn find_by_event(&self, contact: ContactId, event_id: &[u8; 32], outgoing: bool) -> Result<Option<Message>> {
        let chat = self.keys.tag(b"chat", &contact.0);
        let mut st = self.conn.prepare("SELECT seq, v FROM messages WHERE chat = ?1")?;
        let rows = st.query_map([chat.to_vec()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        for row in rows {
            let (seq, v) = row?;
            let m = self.db().decode_message(seq, &chat, &v)?;
            if m.outgoing == outgoing && m.event_id.as_ref() == Some(event_id) {
                return Ok(Some(m));
            }
        }
        Ok(None)
    }

    /// Реакция человека `who` на сообщение с событием `target` (моё или чужое).
    /// Пустая `emoji` — убрать. `command` — событие реакции (отметить виденным).
    /// Возвращает изменённое сообщение.
    pub fn apply_reaction(
        &mut self,
        chat: ContactId,
        target: &[u8; 32],
        who: &[u8; 32],
        mine: bool,
        emoji: &str,
        command: Option<&[u8; 32]>,
    ) -> Result<Option<Message>> {
        let found = match self.find_by_event(chat, target, true)? {
            Some(m) => Some(m),
            None => self.find_by_event(chat, target, false)?,
        };
        let tx = self.conn.transaction()?;
        let changed = {
            let db = Db { conn: &tx, keys: &self.keys };
            if let Some(c) = command {
                db.mark_seen(c)?;
            }
            match found {
                Some(mut m) if m.timer.is_none() => {
                    let before = m.reactions.clone();
                    m.reactions.retain(|x| x.who != *who);
                    if !emoji.is_empty() && m.reactions.len() < MAX_REACTIONS {
                        m.reactions.push(Reaction { who: *who, mine, emoji: emoji.to_string() });
                    }
                    if m.reactions == before {
                        None
                    } else {
                        db.rewrite_message(&m)?;
                        Some(m)
                    }
                }
                _ => None,
            }
        };
        tx.commit()?;
        Ok(changed)
    }

    /// Служебное событие без сообщения в переписке (например, «удалить у всех»):
    /// встаёт в очередь отправки под отрицательным номером.
    pub fn queue_control(&mut self, contact: &Contact, at: u64, event_json: &str) -> Result<()> {
        let mut n = [0u8; 8];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut n);
        let seq = -((i64::from_be_bytes(n) & i64::MAX).max(2));
        let tx = self.conn.transaction()?;
        {
            let db = Db { conn: &tx, keys: &self.keys };
            db.put_contact(contact)?;
            db.put_outbox(contact.id, seq, at, 0, 1, event_json)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Последние `limit` сообщений переписки (до `before`, если задано), по порядку.
    pub fn messages(&self, contact: ContactId, before: Option<i64>, limit: usize) -> Result<Vec<Message>> {
        let chat = self.keys.tag(b"chat", &contact.0);
        let mut st = self.conn.prepare("SELECT seq, v FROM messages WHERE chat = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3")?;
        let rows = st.query_map(params![chat.to_vec(), before.unwrap_or(i64::MAX), limit as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, v) = row?;
            out.push(self.db().decode_message(seq, &chat, &v)?);
        }
        out.reverse();
        Ok(out)
    }

    pub fn set_delivery(&self, contact: ContactId, seq: i64, state: Delivery) -> Result<()> {
        self.db().set_delivery(contact, seq, state)
    }

    // --- Обработанные события ---

    /// Отмечает событие релея как обработанное. `false` — уже было (повтор с другого
    /// релея или после перезапуска): Olm второй раз то же сообщение не расшифрует.
    pub fn mark_seen(&self, event_id: &[u8; 32]) -> Result<bool> {
        self.db().mark_seen(event_id)
    }

    pub fn is_seen(&self, event_id: &[u8; 32]) -> Result<bool> {
        let tag = self.keys.tag(b"seen", event_id);
        let n: i64 = self.conn.query_row("SELECT count(*) FROM seen WHERE tag = ?1", [tag.to_vec()], |r| r.get(0))?;
        Ok(n > 0)
    }

    // --- Настройки ---

    /// Произвольная настройка (например, последний сработавший путь Tor). Имя тоже скрыто.
    pub fn set_setting(&self, name: &str, value: &[u8]) -> Result<()> {
        let id = self.keys.tag(b"setting", name.as_bytes());
        self.db().put(KIND_SETTING, &id, value)
    }

    pub fn setting(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let id = self.keys.tag(b"setting", name.as_bytes());
        self.db().get(KIND_SETTING, &id)
    }
}

/// Расшифрованная запись; стирается из памяти при удалении.
type Plain = Zeroizing<Vec<u8>>;

/// Записи общего вида поверх соединения или транзакции.
struct Db<'a> {
    conn: &'a Connection,
    keys: &'a Keys,
}

impl Db<'_> {
    fn put(&self, kind: u8, id: &[u8], plain: &[u8]) -> Result<()> {
        let v = seal(&self.keys.records, &record_aad(kind, id), plain);
        self.conn.execute(
            "INSERT INTO records (kind, id, v) VALUES (?1, ?2, ?3) ON CONFLICT (kind, id) DO UPDATE SET v = excluded.v",
            params![kind, id, v],
        )?;
        Ok(())
    }

    fn get(&self, kind: u8, id: &[u8]) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let v: Option<Vec<u8>> =
            self.conn.query_row("SELECT v FROM records WHERE kind = ?1 AND id = ?2", params![kind, id], |r| r.get(0)).optional()?;
        v.map(|v| open(&self.keys.records, &record_aad(kind, id), &v)).transpose()
    }

    /// Все записи вида: (ключ строки, расшифрованное содержимое).
    fn all(&self, kind: u8) -> Result<Vec<(Vec<u8>, Plain)>> {
        let mut st = self.conn.prepare("SELECT id, v FROM records WHERE kind = ?1")?;
        let rows = st.query_map([kind], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, v) = row?;
            let plain = open(&self.keys.records, &record_aad(kind, &id), &v)?;
            out.push((id, plain));
        }
        Ok(out)
    }

    fn delete(&self, kind: u8, id: &[u8]) -> Result<()> {
        self.conn.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![kind, id.to_vec()])?;
        Ok(())
    }

    fn put_contact(&self, c: &Contact) -> Result<()> {
        let mut w = Writer::new(4);
        w.raw(&c.id.0).str(&c.name).u64(c.added_at).u64(c.synced_until).u32(c.timer);
        write_relays(&mut w, &c.relays);
        write_relays(&mut w, &c.peer_relays);
        w.bytes(&c.conversation.export(&self.keys.pickle));
        w.raw(&c.peer).u8(u8::from(c.multi)).u8(c.devices.len().min(opal_core::device::MAX_DEVICES * 2) as u8);
        for d in c.devices.iter().take(opal_core::device::MAX_DEVICES * 2) {
            w.raw(&d.identity).bytes(&d.conversation.export(&self.keys.pickle));
        }
        match &c.previous {
            Some((s, until)) => {
                w.u8(1).raw(s).u64(*until);
            }
            None => {
                w.u8(0);
            }
        }
        self.put(KIND_CONTACT, &self.keys.tag(b"contact", &c.id.0), &w.finish())
    }

    fn put_chat(&self, chat: Chat) -> Result<()> {
        match chat {
            Chat::Contact(c) => self.put_contact(c),
            Chat::Group(g) => self.put_group(g),
        }
    }

    fn put_outbox(&self, contact: ContactId, seq: i64, at: u64, part: u32, parts: u32, event_json: &str) -> Result<()> {
        let mut w = Writer::new(2);
        w.raw(&contact.0).raw(&seq.to_be_bytes()).u64(at).u32(part).u32(parts).str(event_json);
        self.put(KIND_OUTBOX, &outbox_id(self.keys, seq, part), &w.finish())
    }

    fn put_part(&self, contact: ContactId, media: &[u8; 16], index: u32, data: &[u8]) -> Result<bool> {
        let id = part_id(self.keys, media, index);
        let v = seal(&self.keys.records, &part_aad(&id), data);
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO parts (id, chat, media, v) VALUES (?1, ?2, ?3, ?4)",
            params![id.to_vec(), self.keys.tag(b"chat", &contact.0).to_vec(), self.keys.tag(b"media", media).to_vec(), v],
        )?;
        Ok(n == 1)
    }

    /// Файл сообщения теперь известен: опоздавшие части найдут, чьи они.
    fn own_media(&self, msg: &Message) -> Result<()> {
        let Some(media) = &msg.media else { return Ok(()) };
        let mut w = Writer::new(1);
        w.raw(&msg.contact.0).raw(&msg.seq.to_be_bytes()).u32(media.chunks());
        self.put(KIND_MEDIA, &self.keys.tag(b"media", &media.id), &w.finish())
    }

    /// Удаляет сообщение, его события из очереди (`queued` — номера частей) и файл.
    fn erase(&self, seq: i64, queued: &[u32], media: Option<&MediaInfo>) -> Result<()> {
        self.conn.execute("DELETE FROM messages WHERE seq = ?1", [seq])?;
        for part in queued {
            self.conn.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![KIND_OUTBOX, outbox_id(self.keys, seq, *part).to_vec()])?;
        }
        if let Some(media) = media {
            self.forget_media(&media.id)?;
        }
        Ok(())
    }

    /// Части файла стираются, а метка «стёрт» не даст лечь тем, что ещё в пути.
    fn forget_media(&self, media: &[u8; 16]) -> Result<()> {
        let tag = self.keys.tag(b"media", media);
        self.conn.execute("DELETE FROM parts WHERE media = ?1", [tag.to_vec()])?;
        let mut w = Writer::new(1);
        w.raw(&[0; 16]).raw(&(-1i64).to_be_bytes()).u32(0);
        self.put(KIND_MEDIA, &tag, &w.finish())
    }

    fn save_identity(&self, identity: &Identity) -> Result<()> {
        let pickled = Zeroizing::new(identity.to_encrypted(&self.keys.pickle));
        self.put(KIND_IDENTITY, b"", pickled.as_bytes())
    }

    fn add_message(&self, contact: ContactId, outgoing: bool, at: u64, state: Delivery, text: &str, meta: MessageMeta) -> Result<Message> {
        let chat = self.keys.tag(b"chat", &contact.0);
        let mut m = Message {
            seq: 0,
            contact,
            outgoing,
            at,
            state,
            text: text.to_string(),
            expires_at: meta.expires_at,
            timer: meta.timer,
            media: meta.media,
            event_id: meta.event_id,
            reply: meta.reply,
            edited: false,
            author: meta.author,
            reactions: Vec::new(),
        };
        let v = self.encode_message(&chat, &m);
        self.conn.execute("INSERT INTO messages (chat, v) VALUES (?1, ?2)", params![chat.to_vec(), v])?;
        m.seq = self.conn.last_insert_rowid();
        Ok(m)
    }

    /// Версия 2: + срок жизни и служебный таймер. Версия 3: + вложение.
    /// Версия 4: + идентификатор события.
    fn encode_message(&self, chat: &[u8; 16], m: &Message) -> Vec<u8> {
        let mut w = Writer::new(7);
        w.raw(&m.contact.0).u8(u8::from(m.outgoing)).u8(m.state.code()).u64(m.at).str(&m.text).u64(m.expires_at);
        match m.timer {
            Some(t) => w.u8(1).u32(t),
            None => w.u8(0),
        };
        match &m.media {
            Some(x) => w
                .u8(1)
                .raw(&x.id)
                .raw(&x.key)
                .u8(x.kind.code())
                .u32(x.size)
                .u32(x.width)
                .u32(x.height)
                .u32(x.duration_ms)
                .bytes(&x.thumb),
            None => w.u8(0),
        };
        match &m.event_id {
            Some(id) => w.u8(1).raw(id),
            None => w.u8(0),
        };
        // Версия 5: ответ, отметка «изменено», имя файла.
        match &m.reply {
            Some(r) => w.u8(1).raw(&r.event).u8(u8::from(r.mine)).str(&r.quote),
            None => w.u8(0),
        };
        w.u8(u8::from(m.edited));
        w.str(m.media.as_ref().map_or("", |x| x.name.as_str()));
        // Версия 6: автор в группе и автор процитированного.
        match &m.author {
            Some(a) => w.u8(1).raw(a),
            None => w.u8(0),
        };
        match m.reply.as_ref().and_then(|r| r.author.as_ref()) {
            Some(a) => w.u8(1).raw(a),
            None => w.u8(0),
        };
        // Версия 7: реакции.
        let reactions = &m.reactions[..m.reactions.len().min(MAX_REACTIONS)];
        w.u8(reactions.len() as u8);
        for x in reactions {
            w.raw(&x.who).u8(u8::from(x.mine)).str(&x.emoji);
        }
        seal(&self.keys.records, &message_aad(chat), &w.finish())
    }

    fn decode_message(&self, seq: i64, chat: &[u8; 16], v: &[u8]) -> Result<Message> {
        let plain = open(&self.keys.records, &message_aad(chat), v)?;
        let (mut r, version) = Reader::any(&plain, &[1, 2, 3, 4, 5, 6, 7])?;
        let contact = ContactId(r.array()?);
        let outgoing = r.u8()? == 1;
        let state = Delivery::from_code(r.u8()?)?;
        let at = r.u64()?;
        let text = r.string()?;
        let (expires_at, timer) = if version >= 2 {
            let expires_at = r.u64()?;
            let timer = if r.u8()? == 1 { Some(r.u32()?) } else { None };
            (expires_at, timer)
        } else {
            (0, None)
        };
        let mut media = if version >= 3 && r.u8()? == 1 {
            Some(MediaInfo {
                id: r.array()?,
                key: r.array()?,
                kind: MediaKind::from_code(r.u8()?).ok_or(StoreError::Corrupt)?,
                size: r.u32()?,
                width: r.u32()?,
                height: r.u32()?,
                duration_ms: r.u32()?,
                thumb: r.bytes()?.to_vec(),
                name: String::new(),
            })
        } else {
            None
        };
        let event_id = if version >= 4 && r.u8()? == 1 { Some(r.array()?) } else { None };
        let (reply, edited) = if version >= 5 {
            let reply = if r.u8()? == 1 { Some(Reply { event: r.array()?, mine: r.u8()? == 1, quote: r.string()?, author: None }) } else { None };
            let edited = r.u8()? == 1;
            let name = r.string()?;
            if let Some(m) = media.as_mut() {
                m.name = name;
            }
            (reply, edited)
        } else {
            (None, false)
        };
        let author = if version >= 6 && r.u8()? == 1 { Some(r.array()?) } else { None };
        let mut reply = reply;
        if version >= 6 && r.u8()? == 1 {
            let a = r.array()?;
            if let Some(x) = reply.as_mut() {
                x.author = Some(a);
            }
        }
        let mut reactions = Vec::new();
        if version >= 7 {
            for _ in 0..r.u8()? {
                reactions.push(Reaction { who: r.array()?, mine: r.u8()? == 1, emoji: r.string()? });
            }
        }
        r.end()?;
        Ok(Message { seq, contact, outgoing, at, state, text, expires_at, timer, media, event_id, reply, edited, author, reactions })
    }

    fn message(&self, contact: ContactId, seq: i64) -> Result<Option<Message>> {
        let chat = self.keys.tag(b"chat", &contact.0);
        let v: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT v FROM messages WHERE seq = ?1 AND chat = ?2", params![seq, chat.to_vec()], |r| r.get(0))
            .optional()?;
        v.map(|v| self.decode_message(seq, &chat, &v)).transpose()
    }

    fn rewrite_message(&self, m: &Message) -> Result<()> {
        let chat = self.keys.tag(b"chat", &m.contact.0);
        let v = self.encode_message(&chat, m);
        self.conn.execute("UPDATE messages SET v = ?1 WHERE seq = ?2 AND chat = ?3", params![v, m.seq, chat.to_vec()])?;
        Ok(())
    }

    fn set_delivery(&self, contact: ContactId, seq: i64, state: Delivery) -> Result<()> {
        let chat = self.keys.tag(b"chat", &contact.0);
        let v: Vec<u8> = self
            .conn
            .query_row("SELECT v FROM messages WHERE seq = ?1 AND chat = ?2", params![seq, chat.to_vec()], |r| r.get(0))
            .optional()?
            .ok_or(StoreError::NotFound)?;
        let mut m = self.decode_message(seq, &chat, &v)?;
        m.state = state;
        let v = self.encode_message(&chat, &m);
        self.conn.execute("UPDATE messages SET v = ?1 WHERE seq = ?2", params![v, seq])?;
        Ok(())
    }

    fn mark_seen(&self, event_id: &[u8; 32]) -> Result<bool> {
        let tag = self.keys.tag(b"seen", event_id);
        let inserted = self.conn.execute("INSERT OR IGNORE INTO seen (tag) VALUES (?1)", [tag.to_vec()])? == 1;
        if inserted {
            let n = self.conn.last_insert_rowid();
            if n % 1000 == 0 {
                self.conn.execute("DELETE FROM seen WHERE n <= ?1", [n - SEEN_LIMIT])?;
            }
        }
        Ok(inserted)
    }
}
