//! Несколько устройств (docs/ARCHITECTURE.md, «Связанные устройства»).
//!
//! - Собеседнику — служебное `0x0E`: «умею», «новое устройство», «устройство убрано».
//! - Своим устройствам — `0x0F` на «свой» адрес: начало привязки, «привет» нового
//!   устройства, контакты, копии отправленного, переименования, отвязка.
//! - Тело события на несколько устройств и метки — в `opal_core::device`.

use std::sync::Arc;

use opal_core::device::{self as cdev, MAX_DEVICES};
use opal_core::group::{GroupReceiver, GroupSecret, GroupSender};
use opal_core::session::{listening_for, sending_for, tags_for};
use opal_core::{Conversation, Invite, Packet, Role};
use opal_store::{Contact, ContactId, ContactStub, Group, Member, OwnDevice, OwnDevices, PeerDevice};
use rand_core::{OsRng, RngCore};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::error::{EngineError, Result};
use crate::peer::{Cmd, PeerState};
use crate::{now, spawn_peer, Engine, EngineEvent, Inner};

/// Задача «своего» канала устройств.
pub(crate) const OWN_ID: ContactId = ContactId([0xFF; 16]);
/// Задача, ждущая ответа на ссылку привязки (на новом устройстве).
pub(crate) const LINK_ID: ContactId = ContactId([0xFE; 16]);
/// Настройка: имя этого устройства, данное главным.
const DEVICE_NAME: &str = "device_name";
/// Сколько слушать прежний секрет пары после отвязки устройства.
pub(crate) const PREVIOUS_GRACE: u64 = 7 * 24 * 60 * 60;

/// Что движок держит в памяти о моих устройствах.
#[derive(Clone, Default)]
pub(crate) struct Devices {
    /// Ключ человека: главного устройства.
    pub person: [u8; 32],
    pub main: bool,
    /// Ключи других моих устройств.
    pub others: Vec<[u8; 32]>,
}

impl Devices {
    pub fn of(own: Option<&OwnDevices>, me: [u8; 32]) -> Self {
        match own {
            None => Self { person: me, main: true, others: Vec::new() },
            Some(o) => Self { person: o.person, main: o.main, others: o.devices.iter().map(|d| d.identity).collect() },
        }
    }
}

impl Inner {
    pub(crate) fn devices(&self) -> Devices {
        self.devices.lock().expect("devices").clone()
    }

    /// Имя этого устройства: данное на главном при привязке, иначе по умолчанию.
    pub(crate) fn device_name(&self) -> String {
        let named = self.store.lock().expect("store").setting(DEVICE_NAME).ok().flatten();
        named
            .and_then(|v| String::from_utf8(v.to_vec()).ok())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| self.config.device_name.clone())
    }

    /// Ключ человека: кто я в группах и в кодах безопасности.
    pub(crate) fn person(&self) -> [u8; 32] {
        self.devices.lock().expect("devices").person
    }

    /// У меня есть другие устройства: копии своего и тело на несколько.
    pub(crate) fn own_multi(&self) -> bool {
        !self.devices.lock().expect("devices").others.is_empty()
    }

    pub(crate) fn set_devices(&self, own: Option<&OwnDevices>) {
        *self.devices.lock().expect("devices") = Devices::of(own, self.me());
    }

    /// Своим другим устройствам (если они есть).
    pub(crate) fn tell_own(&self, p: &ToOwn) {
        if self.own_multi() {
            self.send_cmd(OWN_ID, Cmd::OwnSend { payload: to_own(p) });
        }
    }

    /// Копия моего события для других моих устройств (если они есть).
    pub(crate) fn copy_to_own(&self, chat: ContactId, event: &[u8; 32], at: u64, payload: &[u8]) {
        if self.own_multi() {
            self.send_cmd(OWN_ID, Cmd::OwnSend { payload: own_sent(chat, event, at, payload) });
        }
    }
}

// --- Служебные сообщения ---------------------------------------------------

pub(crate) const DEVICE: u8 = 0x0E;
pub(crate) const OWN: u8 = 0x0F;

/// Собеседнику о моих устройствах.
pub(crate) enum ToContact {
    Caps,
    Added { identity: [u8; 32], fallback: [u8; 32] },
    Removed { identity: [u8; 32], secret: [u8; 32] },
}

/// Контакт для нового моего устройства.
pub(crate) struct ContactSync {
    pub id: ContactId,
    pub name: String,
    pub added_at: u64,
    pub timer: u32,
    pub secret: [u8; 32],
    pub role: Role,
    pub peer: [u8; 32],
    pub relays: Vec<String>,
    pub peer_relays: Vec<String>,
}

/// Своим устройствам.
pub(crate) enum ToOwn {
    Start { person: [u8; 32], secret: [u8; 32] },
    Hello { fallback: [u8; 32], name: String },
    Added { identity: [u8; 32], fallback: [u8; 32], name: String },
    Removed { identity: [u8; 32], secret: [u8; 32], pairs: Vec<(ContactId, [u8; 32])> },
    Contact(Box<ContactSync>),
    Sent { chat: ContactId, event: [u8; 32], at: u64, payload: Vec<u8> },
    Renamed { chat: ContactId, name: String },
    Deleted { chat: ContactId },
    Muted { chat: ContactId, on: bool },
    Ping,
    /// Группа с главного: новая или её новый состав.
    Group(Box<GroupSync>),
    /// Новое устройство — главному: ключ моей сессии отправителя в группе.
    GroupKey { group: ContactId, key: Vec<u8> },
    /// Главное починило релеи пары: где я теперь читаю и где читает собеседник.
    Relays { chat: ContactId, relays: Vec<String>, peer_relays: Vec<String> },
}

/// Группа для другого моего устройства.
pub(crate) struct GroupSync {
    pub id: ContactId,
    pub name: String,
    pub admin: [u8; 32],
    pub via: Option<ContactId>,
    pub version: u32,
    pub secret: [u8; 32],
    pub relays: Vec<String>,
    pub timer: u32,
    pub nick: String,
    pub left: bool,
    pub added_at: u64,
    pub members: Vec<([u8; 32], String, Vec<u8>)>,
}

pub(crate) fn sync_of_group(g: &Group) -> GroupSync {
    GroupSync {
        id: g.id,
        name: g.name.clone(),
        admin: g.admin,
        via: g.via,
        version: g.version,
        secret: *g.secret.as_bytes(),
        relays: g.relays.clone(),
        timer: g.timer,
        nick: g.nick.clone(),
        left: g.left,
        added_at: g.added_at,
        members: g.members.iter().map(|m| (m.identity, m.nick.clone(), m.key.clone())).collect(),
    }
}

fn state_of_sync(s: &GroupSync) -> crate::payload::GroupState {
    crate::payload::GroupState {
        group: s.id.0,
        version: s.version,
        secret: s.secret,
        timer: s.timer,
        name: s.name.clone(),
        relays: s.relays.clone(),
        members: s.members.iter().map(|(identity, nick, key)| crate::payload::GroupMember { identity: *identity, nick: nick.clone(), key: key.clone() }).collect(),
    }
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    let b = &b[..b.len().min(u16::MAX as usize)];
    out.extend_from_slice(&(b.len() as u16).to_be_bytes());
    out.extend_from_slice(b);
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    let s = crate::payload::clip(s, 400);
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn put_list(out: &mut Vec<u8>, list: &[String]) {
    out.push(list.len().min(8) as u8);
    for r in list.iter().take(8) {
        put_str(out, r);
    }
}

struct Cur<'a>(&'a [u8]);

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }
    fn arr<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn str(&mut self) -> Option<String> {
        let n = u16::from_be_bytes(self.take(2)?.try_into().ok()?) as usize;
        Some(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn list(&mut self) -> Option<Vec<String>> {
        let n = self.u8()? as usize;
        (0..n).map(|_| self.str()).collect()
    }
    fn bytes(&mut self) -> Option<Vec<u8>> {
        let n = u16::from_be_bytes(self.take(2)?.try_into().ok()?) as usize;
        Some(self.take(n)?.to_vec())
    }
    fn rest(self) -> &'a [u8] {
        self.0
    }
}

pub(crate) fn to_contact(p: &ToContact) -> Vec<u8> {
    let mut out = vec![DEVICE];
    match p {
        ToContact::Caps => out.push(1),
        ToContact::Added { identity, fallback } => {
            out.push(2);
            out.extend_from_slice(identity);
            out.extend_from_slice(fallback);
        }
        ToContact::Removed { identity, secret } => {
            out.push(3);
            out.extend_from_slice(identity);
            out.extend_from_slice(secret);
        }
    }
    out
}

pub(crate) fn decode_contact(data: &[u8]) -> Option<ToContact> {
    let mut c = Cur(data.strip_prefix(&[DEVICE])?);
    Some(match c.u8()? {
        1 => ToContact::Caps,
        2 => ToContact::Added { identity: c.arr()?, fallback: c.arr()? },
        3 => ToContact::Removed { identity: c.arr()?, secret: c.arr()? },
        _ => return None,
    })
}

fn own_sent(chat: ContactId, event: &[u8; 32], at: u64, payload: &[u8]) -> Vec<u8> {
    to_own(&ToOwn::Sent { chat, event: *event, at, payload: payload.to_vec() })
}

pub(crate) fn to_own(p: &ToOwn) -> Vec<u8> {
    let mut out = vec![OWN];
    match p {
        ToOwn::Start { person, secret } => {
            out.push(1);
            out.extend_from_slice(person);
            out.extend_from_slice(secret);
        }
        ToOwn::Hello { fallback, name } => {
            out.push(2);
            out.extend_from_slice(fallback);
            put_str(&mut out, name);
        }
        ToOwn::Added { identity, fallback, name } => {
            out.push(3);
            out.extend_from_slice(identity);
            out.extend_from_slice(fallback);
            put_str(&mut out, name);
        }
        ToOwn::Removed { identity, secret, pairs } => {
            out.push(4);
            out.extend_from_slice(identity);
            out.extend_from_slice(secret);
            out.extend_from_slice(&(pairs.len() as u16).to_be_bytes());
            for (id, s) in pairs {
                out.extend_from_slice(&id.0);
                out.extend_from_slice(s);
            }
        }
        ToOwn::Contact(s) => {
            out.push(5);
            out.extend_from_slice(&s.id.0);
            put_str(&mut out, &s.name);
            out.extend_from_slice(&s.added_at.to_be_bytes());
            out.extend_from_slice(&s.timer.to_be_bytes());
            out.extend_from_slice(&s.secret);
            out.push(s.role.to_byte());
            out.extend_from_slice(&s.peer);
            put_list(&mut out, &s.relays);
            put_list(&mut out, &s.peer_relays);
        }
        ToOwn::Sent { chat, event, at, payload } => {
            out.push(6);
            out.extend_from_slice(&chat.0);
            out.extend_from_slice(event);
            out.extend_from_slice(&at.to_be_bytes());
            out.extend_from_slice(payload);
        }
        ToOwn::Renamed { chat, name } => {
            out.push(7);
            out.extend_from_slice(&chat.0);
            put_str(&mut out, name);
        }
        ToOwn::Deleted { chat } => {
            out.push(8);
            out.extend_from_slice(&chat.0);
        }
        ToOwn::Muted { chat, on } => {
            out.push(9);
            out.extend_from_slice(&chat.0);
            out.push(u8::from(*on));
        }
        ToOwn::Ping => out.push(10),
        ToOwn::Group(s) => {
            out.push(11);
            out.extend_from_slice(&s.id.0);
            put_str(&mut out, &s.name);
            out.extend_from_slice(&s.admin);
            match s.via {
                Some(v) => {
                    out.push(1);
                    out.extend_from_slice(&v.0);
                }
                None => out.push(0),
            }
            out.extend_from_slice(&s.version.to_be_bytes());
            out.extend_from_slice(&s.secret);
            put_list(&mut out, &s.relays);
            out.extend_from_slice(&s.timer.to_be_bytes());
            put_str(&mut out, &s.nick);
            out.push(u8::from(s.left));
            out.extend_from_slice(&s.added_at.to_be_bytes());
            let members: Vec<_> = s.members.iter().take(crate::payload::MAX_ENTRIES).collect();
            out.push(members.len() as u8);
            for (identity, nick, key) in members {
                out.extend_from_slice(identity);
                put_str(&mut out, nick);
                put_bytes(&mut out, key);
            }
        }
        ToOwn::GroupKey { group, key } => {
            out.push(12);
            out.extend_from_slice(&group.0);
            put_bytes(&mut out, key);
        }
        ToOwn::Relays { chat, relays, peer_relays } => {
            out.push(13);
            out.extend_from_slice(&chat.0);
            put_list(&mut out, relays);
            put_list(&mut out, peer_relays);
        }
    }
    out
}

pub(crate) fn decode_own(data: &[u8]) -> Option<ToOwn> {
    let mut c = Cur(data.strip_prefix(&[OWN])?);
    Some(match c.u8()? {
        1 => ToOwn::Start { person: c.arr()?, secret: c.arr()? },
        2 => ToOwn::Hello { fallback: c.arr()?, name: c.str()? },
        3 => ToOwn::Added { identity: c.arr()?, fallback: c.arr()?, name: c.str()? },
        4 => {
            let (identity, secret) = (c.arr()?, c.arr()?);
            let n = u16::from_be_bytes(c.arr()?) as usize;
            let pairs = (0..n).map(|_| Some((ContactId(c.arr()?), c.arr()?))).collect::<Option<Vec<_>>>()?;
            ToOwn::Removed { identity, secret, pairs }
        }
        5 => ToOwn::Contact(Box::new(ContactSync {
            id: ContactId(c.arr()?),
            name: c.str()?,
            added_at: c.u64()?,
            timer: c.u32()?,
            secret: c.arr()?,
            role: Role::from_byte(c.u8()?)?,
            peer: c.arr()?,
            relays: c.list()?,
            peer_relays: c.list()?,
        })),
        6 => {
            let (chat, event, at) = (ContactId(c.arr()?), c.arr()?, c.u64()?);
            ToOwn::Sent { chat, event, at, payload: c.rest().to_vec() }
        }
        7 => ToOwn::Renamed { chat: ContactId(c.arr()?), name: c.str()? },
        8 => ToOwn::Deleted { chat: ContactId(c.arr()?) },
        9 => ToOwn::Muted { chat: ContactId(c.arr()?), on: c.u8()? == 1 },
        10 => ToOwn::Ping,
        11 => {
            let id = ContactId(c.arr()?);
            let name = c.str()?;
            let admin = c.arr()?;
            let via = match c.u8()? {
                1 => Some(ContactId(c.arr()?)),
                _ => None,
            };
            let (version, secret, relays, timer, nick) = (c.u32()?, c.arr()?, c.list()?, c.u32()?, c.str()?);
            let (left, added_at) = (c.u8()? == 1, c.u64()?);
            let n = c.u8()? as usize;
            let members = (0..n).map(|_| Some((c.arr()?, c.str()?, c.bytes()?))).collect::<Option<Vec<_>>>()?;
            ToOwn::Group(Box::new(GroupSync { id, name, admin, via, version, secret, relays, timer, nick, left, added_at, members }))
        }
        12 => ToOwn::GroupKey { group: ContactId(c.arr()?), key: c.bytes()? },
        13 => ToOwn::Relays { chat: ContactId(c.arr()?), relays: c.list()?, peer_relays: c.list()? },
        _ => return None,
    })
}

/// Ключ моего устройства `device` в группе `group` (на главном — чтобы убрать при отвязке).
fn device_key_setting(group: ContactId, device: &[u8; 32]) -> String {
    let d: String = device[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("devkey_{}_{d}", group.to_hex())
}

/// На другом моём устройстве: группа с главного — новая (заводим со своим ключом
/// отправителя) или её новый состав.
fn on_group_sync(inner: &Arc<Inner>, own: &mut OwnDevices, me: &[u8; 32], s: GroupSync, t: u64) -> bool {
    let id = s.id;
    let existing = inner.store.lock().expect("store").group(id).ok().flatten();
    if let Some(g) = existing {
        if !inner.peers.lock().expect("peers").contains_key(&id) {
            return false;
        }
        if s.left {
            inner.send_cmd(id, Cmd::GroupRemoved { from: g.admin, version: s.version });
        } else {
            inner.send_cmd(id, Cmd::GroupState { from: s.admin, state: Box::new(state_of_sync(&s)) });
        }
        return false;
    }
    if s.left || s.version == 0 {
        return false;
    }
    let mut members = Vec::new();
    for (identity, nick, key) in &s.members {
        if let Ok(receiver) = GroupReceiver::from_key(key) {
            members.push(Member { identity: *identity, nick: nick.clone(), key: key.clone(), receiver });
        }
    }
    let sender = GroupSender::new();
    let key = sender.session_key().to_vec();
    let g = Group {
        id,
        name: s.name,
        admin: s.admin,
        via: s.via,
        version: s.version,
        secret: GroupSecret::from_bytes(s.secret),
        previous: None,
        relays: s.relays,
        timer: s.timer,
        nick: s.nick,
        members,
        sender,
        added_at: s.added_at,
        synced_until: t,
        left: false,
        invited: Vec::new(),
    };
    if inner.store.lock().expect("store").put_group(&g).is_err() {
        return false;
    }
    inner.emit(EngineEvent::GroupChanged { group: id });
    spawn_peer(inner, id, PeerState::Group(Box::new(g)));
    queue_own(inner, own, me, &to_own(&ToOwn::GroupKey { group: id, key }), t);
    true
}

// --- Шифрование для нескольких устройств ------------------------------------

pub(crate) fn random_secret() -> [u8; 32] {
    let mut s = [0u8; 32];
    OsRng.fill_bytes(&mut s);
    s
}

/// Пакет контакту: старое тело, пока у собеседника одно устройство, иначе — копии
/// всем его устройствам. Мои другие устройства получают копию по своему каналу,
/// а о других устройствах собеседник узнаёт только от новой версии (значит, тело
/// на несколько она прочтёт).
pub(crate) fn seal_contact(c: &mut Contact, me: &[u8; 32], payload: &[u8], t: u64) -> opal_core::Result<Packet> {
    if c.devices.is_empty() {
        return c.conversation.encrypt(payload, t);
    }
    let address = c.conversation.sending_address(t);
    let sender = c.conversation.tag(me, t);
    let first = c.conversation.peer_identity();
    let (key, content) = cdev::seal_content(payload)?;
    let mut copies = vec![(c.conversation.tag(&first, t), c.conversation.encrypt_body(key.as_ref())?)];
    for d in &mut c.devices {
        let tag = d.conversation.tag(&d.identity, t);
        copies.push((tag, d.conversation.encrypt_body(key.as_ref())?));
    }
    Ok(Packet { address, body: cdev::pack(sender, &copies, &content)? })
}

/// Расшифровать событие пары: (устройство-отправитель, payload). Новое устройство
/// собеседника, открывшее сессию по моему запасному ключу, добавляется к контакту.
pub(crate) fn open_contact(inner: &Inner, c: &mut Contact, me: &[u8; 32], body: &[u8], t: u64) -> Option<([u8; 32], Vec<u8>)> {
    let current = *c.conversation.address_secret();
    let secrets: Vec<[u8; 32]> = std::iter::once(current).chain(c.previous.filter(|(_, until)| *until > t).map(|(s, _)| s)).collect();
    let role = c.conversation.role();
    if let Some(m) = cdev::unpack(body) {
        for secret in &secrets {
            let Some(copy) = m.copy_for(&tags_for(secret, me, t)) else { continue };
            let sender = m.sender;
            let known = std::iter::once(c.conversation.peer_identity())
                .chain(c.devices.iter().map(|d| d.identity))
                .find(|id| tags_for(secret, id, t).contains(&sender));
            if let Some(id) = known {
                let conv = c.session(&id)?;
                let key = Zeroizing::new(conv.decrypt(copy).ok()?);
                return m.open(&key).map(|data| (id, data));
            }
            return new_peer_device(inner, c, &m, copy, current, role);
        }
        return None;
    }
    if let Ok(data) = c.conversation.decrypt(body) {
        return Some((c.conversation.peer_identity(), data));
    }
    for d in &mut c.devices {
        if let Ok(data) = d.conversation.decrypt(body) {
            return Some((d.identity, data));
        }
    }
    None
}

fn new_peer_device(inner: &Inner, c: &mut Contact, m: &cdev::Multi, copy: &[u8], secret: [u8; 32], role: Role) -> Option<([u8; 32], Vec<u8>)> {
    if c.devices.len() >= MAX_DEVICES {
        return None;
    }
    let mut identity = inner.identity.lock().expect("identity");
    let (conv, key) = identity.session_from_device(copy, secret, role).ok()?;
    let data = m.open(&Zeroizing::new(key))?;
    let _ = inner.store.lock().expect("store").save_identity(&identity);
    drop(identity);
    let id = conv.peer_identity();
    if id == c.conversation.peer_identity() || c.devices.iter().any(|d| d.identity == id) {
        return None;
    }
    c.devices.push(PeerDevice { identity: id, conversation: conv });
    c.multi = true;
    Some((id, data))
}

/// Пакет своим устройствам (всегда тело на несколько: адрес общий).
pub(crate) fn seal_own(own: &mut OwnDevices, me: &[u8; 32], payload: &[u8], t: u64) -> opal_core::Result<Option<Packet>> {
    if own.devices.is_empty() {
        return Ok(None);
    }
    let (key, content) = cdev::seal_content(payload)?;
    let mut copies = Vec::new();
    for d in &mut own.devices {
        let tag = d.conversation.tag(&d.identity, t);
        copies.push((tag, d.conversation.encrypt_body(key.as_ref())?));
    }
    let body = cdev::pack(tags_for(&own.secret, me, t)[1], &copies, &content)?;
    Ok(Some(Packet { address: sending_for(&own.secret, Role::Own, t), body }))
}

fn open_own(inner: &Inner, own: &mut OwnDevices, me: &[u8; 32], body: &[u8], t: u64) -> Option<([u8; 32], Vec<u8>)> {
    let m = cdev::unpack(body)?;
    let copy = m.copy_for(&tags_for(&own.secret, me, t))?;
    let known = own.devices.iter_mut().find(|d| tags_for(&own.secret, &d.identity, t).contains(&m.sender));
    if let Some(d) = known {
        let key = Zeroizing::new(d.conversation.decrypt(copy).ok()?);
        return m.open(&key).map(|data| (d.identity, data));
    }
    // Моё же устройство, о котором я узнал не напрямую: открыло сессию по запасному ключу.
    if own.devices.len() + 1 >= MAX_DEVICES {
        return None;
    }
    let mut identity = inner.identity.lock().expect("identity");
    let (conv, key) = identity.session_from_device(copy, own.secret, Role::Own).ok()?;
    let data = m.open(&Zeroizing::new(key))?;
    let _ = inner.store.lock().expect("store").save_identity(&identity);
    drop(identity);
    let id = conv.peer_identity();
    if id == *me || own.devices.iter().any(|d| d.identity == id) {
        return None;
    }
    own.devices.push(OwnDevice { identity: id, name: String::new(), added_at: t, fallback: [0; 32], conversation: conv });
    Some((id, data))
}

/// Адреса своего канала.
pub(crate) fn own_listening(own: &OwnDevices, t: u64) -> Vec<[u8; 32]> {
    listening_for(&own.secret, Role::Own, t).to_vec()
}

/// Адреса заготовки контакта на новом устройстве.
pub(crate) fn stub_listening(s: &ContactStub, t: u64) -> Vec<[u8; 32]> {
    listening_for(&s.secret, s.role, t).to_vec()
}

/// Контакт для передачи новому моему устройству.
pub(crate) fn sync_of(c: &Contact) -> ContactSync {
    ContactSync {
        id: c.id,
        name: c.name.clone(),
        added_at: c.added_at,
        timer: c.timer,
        secret: *c.conversation.address_secret(),
        role: c.conversation.role(),
        peer: c.peer,
        relays: c.relays.clone(),
        peer_relays: c.peer_relays.clone(),
    }
}

/// Пришёл первый «привет» от устройства собеседника — заготовка становится контактом.
pub(crate) fn complete_stub(inner: &Inner, stub: &ContactStub, me: &[u8; 32], body: &[u8], t: u64) -> Option<(Contact, Vec<u8>)> {
    let m = cdev::unpack(body)?;
    let copy = m.copy_for(&tags_for(&stub.secret, me, t))?;
    let mut identity = inner.identity.lock().expect("identity");
    let (conv, key) = identity.session_from_device(copy, stub.secret, stub.role).ok()?;
    let data = m.open(&Zeroizing::new(key))?;
    let _ = inner.store.lock().expect("store").save_identity(&identity);
    drop(identity);
    let mut c = Contact::new(stub.id, stub.name.clone(), stub.relays.clone(), stub.added_at, conv);
    c.peer_relays = stub.peer_relays.clone();
    c.timer = stub.timer;
    c.peer = stub.peer;
    c.multi = true;
    c.synced_until = t;
    Some((c, data))
}

/// Первое сообщение привязки пришло на новое устройство: дальше — свой канал.
pub(crate) fn complete_link(inner: &Arc<Inner>, conv: Conversation, first: &[u8], relays: Vec<String>, t: u64) -> Result<()> {
    let Some(ToOwn::Start { person, secret }) = decode_own(first) else { return Err(EngineError::UnknownContact) };
    let fallback = {
        let mut identity = inner.identity.lock().expect("identity");
        let f = identity.new_fallback_key()?;
        inner.store.lock().expect("store").save_identity(&identity)?;
        f
    };
    let mut conv = conv;
    conv.set_addresses(secret, Role::Own);
    let main = OwnDevice { identity: conv.peer_identity(), name: String::new(), added_at: t, fallback: [0; 32], conversation: conv };
    let mut own = OwnDevices { person, main: false, secret, fallback, relays, synced_until: t, devices: vec![main], removed: false };
    let me = inner.me();
    let hello = to_own(&ToOwn::Hello { fallback, name: inner.device_name() });
    if let Some(packet) = seal_own(&mut own, &me, &hello, t)? {
        let event = opal_transport::envelope::wrap(&packet, t, inner.config.event_ttl.as_secs())?;
        inner.store.lock().expect("store").queue_raw(OWN_ID, t, &event.as_json())?;
    }
    {
        let store = inner.store.lock().expect("store");
        store.put_own_devices(&own)?;
        store.delete_pending(LINK_ID)?;
    }
    inner.set_devices(Some(&own));
    spawn_peer(inner, OWN_ID, PeerState::Own(Box::new(own)));
    inner.emit(EngineEvent::DevicesChanged);
    Ok(())
}

/// Что сделать задаче своего канала после события.
#[derive(Default)]
pub(crate) struct OwnOutcome {
    pub resubscribe: bool,
    pub flush: bool,
}

/// Событие своего канала: расшифровать и выполнить.
pub(crate) fn on_own_event(inner: &Arc<Inner>, own: &mut OwnDevices, body: &[u8], event_id: &[u8; 32], t: u64) -> OwnOutcome {
    let me = inner.me();
    let mut out = OwnOutcome::default();
    let Some((from, data)) = open_own(inner, own, &me, body, t) else {
        let _ = inner.store.lock().expect("store").mark_seen(event_id);
        return out;
    };
    {
        let store = inner.store.lock().expect("store");
        let _ = store.put_own_devices(own);
        let _ = store.mark_seen(event_id);
    }
    let from_main = from == own.person;
    match decode_own(&data) {
        // Новое устройство прислало запасной ключ — главное представляет его всем.
        Some(ToOwn::Hello { fallback, name }) if own.main => {
            let Some(d) = own.devices.iter_mut().find(|d| d.identity == from) else { return out };
            d.fallback = fallback;
            if !name.trim().is_empty() && d.name.is_empty() {
                d.name = crate::group::clean(&name, 64, "");
            }
            let name = d.name.clone();
            let contacts = inner.store.lock().expect("store").contacts().unwrap_or_default();
            for c in &contacts {
                inner.send_cmd(c.id, Cmd::Control { payload: to_contact(&ToContact::Added { identity: from, fallback }) });
            }
            let mut queue = vec![to_own(&ToOwn::Added { identity: from, fallback, name })];
            // И своё имя главного — чтобы новое не показывало его «без имени».
            queue.push(to_own(&ToOwn::Added { identity: me, fallback: own.fallback, name: inner.device_name() }));
            queue.extend(contacts.iter().map(|c| to_own(&ToOwn::Contact(Box::new(sync_of(c))))));
            let groups = inner.store.lock().expect("store").groups().unwrap_or_default();
            for g in groups.iter().filter(|g| g.version > 0 && !g.left) {
                queue.push(to_own(&ToOwn::Group(Box::new(sync_of_group(g)))));
            }
            for p in queue {
                queue_own(inner, own, &me, &p, t);
            }
            let _ = inner.store.lock().expect("store").put_own_devices(own);
            out.flush = true;
            inner.emit(EngineEvent::DevicesChanged);
        }
        // Главное назвало это устройство (так его видно в списке на всех).
        Some(ToOwn::Added { identity, name, .. }) if from_main && identity == me => {
            let name = crate::group::clean(&name, 64, "");
            if !name.is_empty() {
                let _ = inner.store.lock().expect("store").set_setting(DEVICE_NAME, name.as_bytes());
                inner.emit(EngineEvent::DevicesChanged);
            }
        }
        // Главное привязало ещё одно устройство: открываю с ним сессию.
        Some(ToOwn::Added { identity, fallback, name }) if from_main && identity != me => {
            if !own.devices.iter().any(|d| d.identity == identity) && own.devices.len() + 1 < MAX_DEVICES {
                let conv = inner.identity.lock().expect("identity").session_to_device(identity, fallback, own.secret, Role::Own);
                if let Ok(conv) = conv {
                    own.devices.push(OwnDevice { identity, name, added_at: t, fallback, conversation: conv });
                    queue_own(inner, own, &me, &to_own(&ToOwn::Ping), t);
                    let _ = inner.store.lock().expect("store").put_own_devices(own);
                    inner.set_devices(Some(own));
                    out.flush = true;
                    inner.emit(EngineEvent::DevicesChanged);
                }
            } else if let Some(d) = own.devices.iter_mut().find(|d| d.identity == identity) {
                d.fallback = fallback;
                d.name = name;
                let _ = inner.store.lock().expect("store").put_own_devices(own);
                inner.emit(EngineEvent::DevicesChanged);
            }
        }
        Some(ToOwn::Contact(s)) if from_main => {
            let store = inner.store.lock().expect("store");
            let known = store.contact(s.id).ok().flatten().is_some() || store.contact_stubs().unwrap_or_default().iter().any(|x| x.id == s.id);
            if !known {
                let stub = ContactStub {
                    id: s.id,
                    name: s.name,
                    relays: s.relays,
                    peer_relays: s.peer_relays,
                    added_at: s.added_at,
                    timer: s.timer,
                    secret: s.secret,
                    role: s.role,
                    peer: s.peer,
                };
                if store.put_contact_stub(&stub).is_ok() {
                    drop(store);
                    let id = stub.id;
                    spawn_peer(inner, id, PeerState::Stub(Box::new(stub)));
                    inner.emit(EngineEvent::ContactAdded { contact: id });
                }
            }
        }
        Some(ToOwn::Sent { chat, event, at, payload }) => inner.send_cmd(chat, Cmd::Copy { event, at, payload }),
        Some(ToOwn::Group(s)) if from_main => out.flush = on_group_sync(inner, own, &me, *s, t),
        // Новое устройство прислало свой ключ в группе: главное передаёт создателю.
        Some(ToOwn::Relays { chat, relays, peer_relays }) if from_main => {
            inner.send_cmd(chat, Cmd::SetRelays { relays, peer_relays });
        }
        Some(ToOwn::GroupKey { group, key }) if own.main => {
            let _ = inner.store.lock().expect("store").set_setting(&device_key_setting(group, &from), &key);
            inner.send_cmd(group, Cmd::OwnKey { add: Some(key), remove: None });
        }
        Some(ToOwn::Renamed { chat, name }) => {
            let (reply, _) = oneshot::channel();
            inner.send_cmd(chat, Cmd::Rename { name, reply });
        }
        Some(ToOwn::Deleted { chat }) => {
            let inner = inner.clone();
            tokio::spawn(async move { drop_chat(&inner, chat).await });
        }
        Some(ToOwn::Muted { chat, on }) => {
            let _ = inner.store.lock().expect("store").set_setting(&crate::mute_key(chat), &[u8::from(on)]);
            inner.emit(EngineEvent::Resync);
        }
        Some(ToOwn::Removed { identity, secret, pairs }) if from_main => {
            if identity == me {
                // Меня отвязали: своим больше не пишу, пары живут дальше без меня.
                own.removed = true;
                own.devices.clear();
                let _ = inner.store.lock().expect("store").put_own_devices(own);
                inner.set_devices(Some(own));
                inner.emit(EngineEvent::DevicesChanged);
                return out;
            }
            own.devices.retain(|d| d.identity != identity);
            own.secret = secret;
            for d in &mut own.devices {
                d.conversation.set_addresses(secret, Role::Own);
            }
            for (chat, s) in pairs {
                inner.send_cmd(chat, Cmd::NewSecret { secret: s });
            }
            let _ = inner.store.lock().expect("store").put_own_devices(own);
            inner.set_devices(Some(own));
            out.resubscribe = true;
            inner.emit(EngineEvent::DevicesChanged);
        }
        _ => {}
    }
    out
}

/// Зашифровать и поставить в очередь своего канала.
pub(crate) fn queue_own(inner: &Inner, own: &mut OwnDevices, me: &[u8; 32], payload: &[u8], t: u64) {
    let Ok(Some(packet)) = seal_own(own, me, payload, t) else { return };
    let Ok(event) = opal_transport::envelope::wrap(&packet, t, inner.config.event_ttl.as_secs()) else { return };
    let mut store = inner.store.lock().expect("store");
    let _ = store.put_own_devices(own);
    let _ = store.queue_raw(OWN_ID, t, &event.as_json());
}

/// Убрать чат у себя (удалён на другом моём устройстве).
async fn drop_chat(inner: &Arc<Inner>, chat: ContactId) {
    let handle = inner.peers.lock().expect("peers").remove(&chat);
    if let Some(h) = handle {
        h.task.abort();
        let _ = h.task.await;
    }
    let mut store = inner.store.lock().expect("store");
    let _ = store.delete_contact(chat);
    let _ = store.delete_contact_stub(chat);
    let _ = store.delete_group(chat);
    drop(store);
    inner.emit(EngineEvent::Resync);
}

/// Привязка на главном: принять ссылку нового устройства.
pub(crate) fn link(inner: &Inner, own: &mut OwnDevices, invite: &Invite, name: &str, t: u64) -> Result<()> {
    if !own.main || own.removed {
        return Err(EngineError::NotMain);
    }
    if own.devices.len() + 1 >= MAX_DEVICES {
        return Err(EngineError::TooManyDevices);
    }
    if invite.identity_key == inner.me() || own.devices.iter().any(|d| d.identity == invite.identity_key) {
        return Err(EngineError::InviteUsed(OWN_ID));
    }
    let start = to_own(&ToOwn::Start { person: own.person, secret: own.secret });
    let (mut conv, packet) = inner.identity.lock().expect("identity").accept_invite(invite, &start, t)?;
    conv.set_addresses(own.secret, Role::Own);
    own.devices.push(OwnDevice {
        identity: invite.identity_key,
        name: crate::group::clean(name, 64, ""),
        added_at: t,
        fallback: [0; 32],
        conversation: conv,
    });
    for r in &invite.relays {
        if !own.relays.contains(r) && own.relays.len() < 8 {
            own.relays.push(r.clone());
        }
    }
    let event = opal_transport::envelope::wrap(&packet, t, inner.config.event_ttl.as_secs())?;
    let mut store = inner.store.lock().expect("store");
    store.put_own_devices(own)?;
    store.queue_raw(OWN_ID, t, &event.as_json())?;
    drop(store);
    inner.set_devices(Some(own));
    inner.emit(EngineEvent::DevicesChanged);
    Ok(())
}

/// Отвязка на главном: всем устройствам — новый свой секрет и новые секреты пар.
pub(crate) fn unlink(inner: &Inner, own: &mut OwnDevices, identity: [u8; 32], pairs: Vec<(ContactId, [u8; 32])>, t: u64) -> Result<()> {
    if !own.main {
        return Err(EngineError::NotMain);
    }
    if !own.devices.iter().any(|d| d.identity == identity) {
        return Err(EngineError::UnknownContact);
    }
    let me = inner.me();
    let secret = random_secret();
    // Сначала по старому адресу: всем, включая отвязанное (оно узнает, что его убрали).
    queue_own(inner, own, &me, &to_own(&ToOwn::Removed { identity, secret, pairs }), t);
    own.devices.retain(|d| d.identity != identity);
    own.secret = secret;
    for d in &mut own.devices {
        d.conversation.set_addresses(secret, Role::Own);
    }
    inner.store.lock().expect("store").put_own_devices(own)?;
    inner.set_devices(Some(own));
    inner.emit(EngineEvent::DevicesChanged);
    Ok(())
}

/// Что сделать задаче контакта после служебного «об устройствах».
#[derive(Default)]
pub(crate) struct ContactOutcome {
    pub flush: bool,
    pub resubscribe: bool,
}

/// Служебное «об устройствах» от собеседника. Контакт и отметку о событии
/// сохраняет вызывающий.
pub(crate) fn on_contact_device(inner: &Inner, c: &mut Contact, me: &[u8; 32], from: [u8; 32], msg: ToContact, t: u64) -> ContactOutcome {
    let mut out = ContactOutcome::default();
    c.multi = true;
    // Устройства добавляет и убирает только главное устройство собеседника.
    let from_person = from == c.peer;
    match msg {
        ToContact::Caps => {}
        ToContact::Added { identity, fallback } if from_person => {
            let known = identity == c.conversation.peer_identity() || c.devices.iter().any(|d| d.identity == identity);
            if known || identity == *me || c.devices.len() >= MAX_DEVICES {
                return out;
            }
            let secret = *c.conversation.address_secret();
            let made = inner.identity.lock().expect("identity").session_to_device(identity, fallback, secret, c.conversation.role());
            let Ok(conversation) = made else { return out };
            c.devices.push(PeerDevice { identity, conversation });
            // «Привет» новому устройству: по нему оно заведёт меня у себя.
            if let Ok(packet) = seal_contact(c, me, &to_contact(&ToContact::Caps), t) {
                if let Ok(event) = opal_transport::envelope::wrap(&packet, t, inner.config.event_ttl.as_secs()) {
                    let _ = inner.store.lock().expect("store").queue_control(c, t, &event.as_json());
                    out.flush = true;
                }
            }
        }
        ToContact::Removed { identity, secret } if from_person => {
            c.devices.retain(|d| d.identity != identity);
            move_pair(c, secret, t);
            out.resubscribe = true;
        }
        _ => {}
    }
    out
}

/// Пара переезжает на новый секрет; прежний слушаем ещё неделю (опоздавшие).
pub(crate) fn move_pair(c: &mut Contact, secret: [u8; 32], t: u64) {
    let old = *c.conversation.address_secret();
    if old == secret {
        return;
    }
    let role = c.conversation.role();
    c.previous = Some((old, t + PREVIOUS_GRACE));
    c.conversation.set_addresses(secret, role);
    for d in &mut c.devices {
        d.conversation.set_addresses(secret, role);
    }
}

// --- Для интерфейса ----------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DeviceEntry {
    pub identity: [u8; 32],
    pub name: String,
    pub added_at: u64,
    /// Это устройство.
    pub this: bool,
    /// Главное.
    pub main: bool,
}

#[derive(Debug, Clone)]
pub struct DevicesInfo {
    /// Это устройство главное (у одиночного — тоже).
    pub main: bool,
    /// Это устройство отвязали.
    pub removed: bool,
    pub list: Vec<DeviceEntry>,
}

impl Engine {
    /// Мои устройства.
    pub fn devices(&self) -> Result<DevicesInfo> {
        let me = self.identity_key();
        let own = self.inner.store.lock().expect("store").own_devices()?;
        let Some(own) = own else {
            return Ok(DevicesInfo {
                main: true,
                removed: false,
                list: vec![DeviceEntry { identity: me, name: self.inner.device_name(), added_at: 0, this: true, main: true }],
            });
        };
        let mut list = vec![DeviceEntry { identity: me, name: self.inner.device_name(), added_at: 0, this: true, main: own.main }];
        list.extend(own.devices.iter().map(|d| DeviceEntry {
            identity: d.identity,
            name: d.name.clone(),
            added_at: d.added_at,
            this: false,
            main: d.identity == own.person,
        }));
        Ok(DevicesInfo { main: own.main, removed: own.removed, list })
    }

    /// Новое устройство: ссылка (и QR) для привязки к главному. Только на пустом камне.
    pub fn device_link(&self) -> Result<String> {
        {
            let store = self.inner.store.lock().expect("store");
            if store.own_devices()?.is_some() || !store.contacts()?.is_empty() || !store.groups()?.is_empty() {
                return Err(EngineError::NotEmpty);
            }
        }
        let t = now();
        let relays = self.inner.invite_relays();
        let (invite, pending) = {
            let mut identity = self.inner.identity.lock().expect("identity");
            let made = identity.create_device_link(relays.clone(), t)?;
            self.inner.store.lock().expect("store").save_identity(&identity)?;
            made
        };
        let record = opal_store::PendingRecord { id: LINK_ID, name: String::new(), relays, created_at: t, invite: pending };
        self.inner.store.lock().expect("store").put_pending(&record)?;
        spawn_peer(&self.inner, LINK_ID, PeerState::Pending(record));
        Ok(invite.to_device_link()?)
    }

    /// Главное: привязать новое устройство по его ссылке.
    pub async fn link_device(&self, link: &str, name: &str) -> Result<()> {
        let invite = Invite::parse_device_link(link)?;
        if invite.is_expired(now()) {
            return Err(EngineError::Core(opal_core::CoreError::InviteExpired));
        }
        if !self.inner.peers.lock().expect("peers").contains_key(&OWN_ID) {
            let t = now();
            let me = self.identity_key();
            let fallback = {
                let mut identity = self.inner.identity.lock().expect("identity");
                let f = identity.new_fallback_key()?;
                self.inner.store.lock().expect("store").save_identity(&identity)?;
                f
            };
            let own = OwnDevices {
                person: me,
                main: true,
                secret: random_secret(),
                fallback,
                relays: self.inner.invite_relays(),
                synced_until: t,
                devices: Vec::new(),
                removed: false,
            };
            self.inner.store.lock().expect("store").put_own_devices(&own)?;
            spawn_peer(&self.inner, OWN_ID, PeerState::Own(Box::new(own)));
        }
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(OWN_ID, Cmd::Link { invite: Box::new(invite), name: name.to_string(), reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Главное: отвязать устройство. Пары и свой канал переезжают на новые секреты.
    pub async fn unlink_device(&self, identity: [u8; 32]) -> Result<()> {
        if !self.inner.devices().main {
            return Err(EngineError::NotMain);
        }
        let contacts = self.inner.store.lock().expect("store").contacts()?;
        let pairs: Vec<(ContactId, [u8; 32])> = contacts.iter().map(|c| (c.id, random_secret())).collect();
        for (id, secret) in &pairs {
            let _ = self.peer_cmd(*id, Cmd::Rotate { removed: identity, secret: *secret }).await;
        }
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(OWN_ID, Cmd::Unlink { identity, pairs, reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)??;
        // Своим уже на новом адресе: ключ отвязанного убираем из групп (новый секрет).
        let groups = self.inner.store.lock().expect("store").groups()?;
        for g in groups.iter().filter(|g| g.version > 0 && !g.left) {
            let name = device_key_setting(g.id, &identity);
            let key = self.inner.store.lock().expect("store").setting(&name)?;
            if let Some(key) = key.filter(|k| !k.is_empty()) {
                let _ = self.inner.store.lock().expect("store").set_setting(&name, &[]);
                self.inner.send_cmd(g.id, Cmd::OwnKey { add: None, remove: Some(key.to_vec()) });
            }
        }
        Ok(())
    }
}

/// Новый контакт на главном: представить ему мои устройства и передать его им.
pub(crate) fn on_new_contact(inner: &Inner, id: ContactId) {
    let devices = inner.devices();
    if !devices.main || devices.others.is_empty() {
        return;
    }
    let (own, contact) = {
        let store = inner.store.lock().expect("store");
        (store.own_devices().ok().flatten(), store.contact(id).ok().flatten())
    };
    let (Some(own), Some(contact)) = (own, contact) else { return };
    for d in own.devices.iter().filter(|d| d.fallback != [0; 32]) {
        inner.send_cmd(id, Cmd::Control { payload: to_contact(&ToContact::Added { identity: d.identity, fallback: d.fallback }) });
    }
    inner.send_cmd(OWN_ID, Cmd::OwnSend { payload: to_own(&ToOwn::Contact(Box::new(sync_of(&contact)))) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_roundtrip() {
        let id = ContactId([3; 16]);
        assert!(matches!(decode_contact(&to_contact(&ToContact::Caps)), Some(ToContact::Caps)));
        let added = to_contact(&ToContact::Added { identity: [1; 32], fallback: [2; 32] });
        assert!(matches!(decode_contact(&added), Some(ToContact::Added { identity, fallback }) if identity == [1; 32] && fallback == [2; 32]));
        let sync = ContactSync {
            id,
            name: "Боб".into(),
            added_at: 5,
            timer: 60,
            secret: [4; 32],
            role: Role::Invitee,
            peer: [5; 32],
            relays: vec!["wss://a".into()],
            peer_relays: vec!["wss://b".into()],
        };
        match decode_own(&to_own(&ToOwn::Contact(Box::new(sync)))) {
            Some(ToOwn::Contact(s)) => {
                assert_eq!((s.name.as_str(), s.timer, s.role, s.peer_relays[0].as_str()), ("Боб", 60, Role::Invitee, "wss://b"));
            }
            _ => panic!("контакт не разобрался"),
        }
        let removed = to_own(&ToOwn::Removed { identity: [6; 32], secret: [7; 32], pairs: vec![(id, [8; 32])] });
        assert!(matches!(decode_own(&removed), Some(ToOwn::Removed { pairs, .. }) if pairs == vec![(id, [8; 32])]));
        let sent = own_sent(id, &[9; 32], 77, b"\x01hi");
        assert!(matches!(decode_own(&sent), Some(ToOwn::Sent { at: 77, payload, .. }) if payload == b"\x01hi"));
        assert!(decode_own(&[OWN, 99]).is_none());
    }
}
