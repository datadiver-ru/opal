//! Группы в движке: создание, приглашение, вступление, выход, состав.
//!
//! Сообщения группы идут на её общий адрес (opal_core::group), а всё, что
//! меняет состав, — по перепискам пар с создателем (Olm, тип `0x0D`):
//!
//! 1. Создатель зовёт контакт: «приглашение» с названием группы.
//! 2. Позванный соглашается: присылает своё имя в группе и ключ своей сессии
//!    отправителя.
//! 3. Создатель добавляет его, **меняет секрет группы** и раздаёт всем новый состав:
//!    секрет, релеи, таймер, участники с их ключами. Новый участник не прочтёт
//!    прошлую переписку: она на адресах старого секрета.
//! 4. Выход или удаление — тоже новый секрет: ушедший не видит новый адрес, а его
//!    ключ больше не принимается.
//!
//! Задача группы — та же, что у контакта (peer.rs, `PeerState::Group`): своя
//! цепочка Tor, свои соединения, очередь отправки. Прежний секрет читается ещё
//! [`PREVIOUS_GRACE`]: участник, до которого новый состав ещё не дошёл, пишет
//! по-старому, и его сообщения не теряются.
//!
//! Чему приходится доверять: участников, которых нет в моих контактах, мне
//! представляет создатель. Он мог бы подменить их ключи — поэтому в составе
//! видно, кто из участников мой проверенный контакт, а кто нет.

use std::collections::HashMap;
use std::sync::Arc;

use opal_core::group::{GroupReceiver, GroupSecret, GroupSender};
use opal_store::{ContactId, Group, GroupInvite, Member};
use tokio::sync::oneshot;

use crate::error::{EngineError, Result};
use crate::payload::{self, GroupMember, GroupState, Payload};
use crate::peer::{Cmd, PeerState};
use crate::{now, spawn_peer, unread_in, Engine, EngineEvent, Inner};

/// Сколько читать адреса прежнего секрета после смены состава.
pub(crate) const PREVIOUS_GRACE: u64 = 7 * 24 * 60 * 60;
/// Неотвеченные приглашения в группу забываются через неделю.
pub(crate) const INVITED_FOR: u64 = 7 * 24 * 60 * 60;

/// Группа для интерфейса.
#[derive(Debug, Clone)]
pub struct GroupInfo {
    pub id: ContactId,
    pub name: String,
    /// Я создатель (могу звать, удалять, переименовывать).
    pub admin: bool,
    /// Создатель ещё не прислал состав (я только что согласился).
    pub joining: bool,
    /// Я вышел или меня удалили.
    pub left: bool,
    pub timer: u32,
    pub unread: u32,
    pub muted: bool,
    pub added_at: u64,
    pub members: Vec<MemberInfo>,
    /// У создателя: кого позвали, а он ещё не ответил.
    pub invited: Vec<ContactId>,
}

#[derive(Debug, Clone)]
pub struct MemberInfo {
    pub identity: [u8; 32],
    pub nick: String,
    pub me: bool,
    pub admin: bool,
    /// Этот участник — мой контакт (тот же ключ личности, что в нашей паре).
    pub contact: Option<ContactId>,
}

/// Меня позвали в группу.
#[derive(Debug, Clone)]
pub struct GroupInviteInfo {
    pub group: ContactId,
    pub name: String,
    pub from: ContactId,
    pub from_name: String,
    pub at: u64,
}

/// Метка «сессия отправителя и номер в храповике»: по ней отсеиваются повторы,
/// даже если релей переупаковал сообщение в новое событие.
pub(crate) fn tag(session: &[u8; 32], index: u32) -> [u8; 32] {
    let mut t = [0u8; 32];
    t[..28].copy_from_slice(&session[..28]);
    t[28..].copy_from_slice(&index.to_be_bytes());
    t
}

/// Состав, как его раздаёт создатель.
pub(crate) fn state_of(g: &Group) -> GroupState {
    GroupState {
        group: g.id.0,
        version: g.version,
        secret: *g.secret.as_bytes(),
        timer: g.timer,
        name: g.name.clone(),
        relays: g.relays.clone(),
        members: g.members.iter().map(|m| GroupMember { identity: m.identity, nick: m.nick.clone(), key: m.key.clone() }).collect(),
    }
}

/// Сколько людей в группе (у человека может быть несколько записей — по устройству).
pub(crate) fn people(g: &Group) -> usize {
    let mut seen: Vec<&[u8; 32]> = Vec::new();
    for m in &g.members {
        if !seen.contains(&&m.identity) {
            seen.push(&m.identity);
        }
    }
    seen.len()
}

/// У создателя: участник `from` прислал ключи всех своих устройств. Убрано
/// устройство — новый секрет (отвязанное не прочтёт дальнейшее). `false` — ничего
/// не изменилось или так нельзя.
pub(crate) fn apply_keys(g: &mut Group, from: &[u8; 32], keys: &[Vec<u8>], t: u64) -> bool {
    let Some(nick) = g.member(from).map(|m| m.nick.clone()) else { return false };
    let mut wanted: Vec<&Vec<u8>> = Vec::new();
    for k in keys.iter().take(opal_core::device::MAX_DEVICES) {
        if !wanted.contains(&k) {
            wanted.push(k);
        }
    }
    let (mut mine, rest): (Vec<Member>, Vec<Member>) = std::mem::take(&mut g.members).into_iter().partition(|m| &m.identity == from);
    let same = mine.len() == wanted.len() && mine.iter().all(|m| wanted.contains(&&m.key));
    if wanted.is_empty() || same || rest.len() + wanted.len() > payload::MAX_ENTRIES {
        g.members = rest;
        g.members.append(&mut mine);
        return false;
    }
    let removed = mine.iter().any(|m| !wanted.contains(&&m.key));
    g.members = rest;
    for k in wanted {
        if let Some(i) = mine.iter().position(|m| &m.key == k) {
            g.members.push(mine.swap_remove(i));
        } else if let Ok(receiver) = GroupReceiver::from_key(k) {
            g.members.push(Member { identity: *from, nick: nick.clone(), key: k.clone(), receiver });
        }
    }
    if removed {
        rotate(g, t);
    } else {
        g.version += 1;
    }
    true
}

/// Группа изменилась: интерфейсу — событие, моим другим устройствам (с главного) — состав.
pub(crate) fn group_changed(inner: &Inner, g: &Group) {
    inner.emit(EngineEvent::GroupChanged { group: g.id });
    if inner.devices().main {
        inner.tell_own(&crate::device::ToOwn::Group(Box::new(crate::device::sync_of_group(g))));
    }
}

/// Новый секрет (прежний читается ещё [`PREVIOUS_GRACE`]) и новый номер состава.
pub(crate) fn rotate(g: &mut Group, t: u64) {
    let old = std::mem::replace(&mut g.secret, GroupSecret::generate());
    g.previous = Some((old, t + PREVIOUS_GRACE));
    g.version += 1;
}

/// Принять состав от создателя. `false` — не от него, старый или мусор.
pub(crate) fn apply_state(g: &mut Group, me: &[u8; 32], from: &[u8; 32], st: &GroupState, t: u64) -> bool {
    if from != &g.admin || st.version <= g.version || st.group != g.id.0 {
        return false;
    }
    if st.secret != *g.secret.as_bytes() {
        let new = GroupSecret::from_bytes(st.secret);
        if g.version == 0 {
            g.secret = new;
        } else {
            let old = std::mem::replace(&mut g.secret, new);
            g.previous = Some((old, t + PREVIOUS_GRACE));
        }
    }
    g.version = st.version;
    g.name = clean(&st.name, payload::MAX_GROUP_NAME, &g.name);
    if !st.relays.is_empty() {
        g.relays = st.relays.clone();
    }
    g.timer = if crate::TIMERS.contains(&st.timer) { st.timer } else { 0 };
    let mut old = std::mem::take(&mut g.members);
    for m in st.members.iter().take(payload::MAX_ENTRIES) {
        // У человека может быть несколько устройств — запись на каждый ключ.
        if g.members.iter().any(|x| x.identity == m.identity && x.key == m.key) {
            continue;
        }
        // Тот же участник с тем же ключом — его сессию не пересоздаём.
        let nick = clean(&m.nick, payload::MAX_NICK, "?");
        if let Some(i) = old.iter().position(|x| x.identity == m.identity && x.key == m.key) {
            let mut kept = old.swap_remove(i);
            kept.nick = nick;
            g.members.push(kept);
        } else if let Ok(receiver) = GroupReceiver::from_key(&m.key) {
            g.members.push(Member { identity: m.identity, nick, key: m.key.clone(), receiver });
        }
    }
    g.left = !g.members.iter().any(|m| &m.identity == me);
    true
}

/// Обрезанная по краям строка не длиннее `max` байт, пустая — `fallback`.
pub(crate) fn clean(s: &str, max: usize, fallback: &str) -> String {
    let s = payload::clip(s.trim(), max).trim();
    if s.is_empty() { fallback.to_string() } else { s.to_string() }
}

impl Inner {
    /// Мой ключ личности.
    pub(crate) fn me(&self) -> [u8; 32] {
        self.identity.lock().expect("identity").identity_key()
    }

    /// Мой контакт с этим ключом личности.
    pub(crate) fn contact_by_identity(&self, identity: &[u8; 32]) -> Option<ContactId> {
        let contacts = self.store.lock().expect("store").contacts().ok()?;
        contacts.into_iter().find(|c| &c.peer == identity).map(|c| c.id)
    }

    /// Команда другой задаче, не дожидаясь, пока в её очереди освободится место
    /// (две задачи, ждущие друг друга, иначе замерли бы).
    pub(crate) fn send_cmd(&self, id: ContactId, cmd: Cmd) {
        let Some(tx) = self.peers.lock().expect("peers").get(&id).map(|h| h.cmds.clone()) else { return };
        tokio::spawn(async move {
            let _ = tx.send(cmd).await;
        });
    }

    /// Служебное сообщение контакту (зашифрует и отправит его задача).
    pub(crate) fn control(&self, contact: ContactId, payload: Vec<u8>) {
        self.send_cmd(contact, Cmd::Control { payload });
    }
}

/// Контакт прислал служебное сообщение о группе. Сессия контакта уже сохранена.
pub(crate) fn on_control(inner: &Arc<Inner>, from: ContactId, from_identity: [u8; 32], p: Payload) {
    let t = now();
    match p {
        // Приглашения принимает главное устройство; остальные получат группу от него.
        Payload::GroupInvite { .. } if !inner.devices().main => {}
        Payload::GroupKeys { group, keys } => {
            inner.send_cmd(ContactId(group), Cmd::GroupKeys { from: from_identity, keys });
        }
        Payload::GroupInvite { group, name } => {
            let id = ContactId(group);
            let store = inner.store.lock().expect("store");
            if store.group(id).ok().flatten().is_some_and(|g| !g.left) {
                return;
            }
            let name = clean(&name, payload::MAX_GROUP_NAME, "");
            if name.is_empty() || store.put_group_invite(&GroupInvite { group: id, name, from, at: t }).is_err() {
                return;
            }
            drop(store);
            inner.emit(EngineEvent::GroupInvited { group: id });
        }
        Payload::GroupJoin { group, nick, key } => {
            inner.send_cmd(ContactId(group), Cmd::GroupJoined { contact: from, identity: from_identity, nick, key });
        }
        Payload::GroupLeave { group } => {
            inner.send_cmd(ContactId(group), Cmd::GroupLeft { contact: from, identity: from_identity });
        }
        Payload::GroupState(st) => {
            let id = ContactId(st.group);
            if inner.peers.lock().expect("peers").contains_key(&id) {
                inner.send_cmd(id, Cmd::GroupState { from: from_identity, state: st });
                return;
            }
            // Задачи ещё нет: это первый состав после моего согласия.
            let me = inner.person();
            let store = inner.store.lock().expect("store");
            let Ok(Some(mut g)) = store.group(id) else { return };
            if g.left && g.version > 0 {
                return;
            }
            if !apply_state(&mut g, &me, &from_identity, &st, t) || store.put_group(&g).is_err() {
                return;
            }
            drop(store);
            group_changed(inner, &g);
            if !g.left {
                spawn_peer(inner, id, PeerState::Group(Box::new(g)));
            }
        }
        Payload::GroupRemoved { group, version } => {
            let id = ContactId(group);
            let store = inner.store.lock().expect("store");
            // Распустили, пока я думал над приглашением.
            if store.group_invites().unwrap_or_default().iter().any(|i| i.group == id && i.from == from) {
                let _ = store.delete_group_invite(id);
                drop(store);
                inner.emit(EngineEvent::GroupChanged { group: id });
                return;
            }
            drop(store);
            if inner.peers.lock().expect("peers").contains_key(&id) {
                inner.send_cmd(id, Cmd::GroupRemoved { from: from_identity, version });
                return;
            }
            let store = inner.store.lock().expect("store");
            let Ok(Some(mut g)) = store.group(id) else { return };
            if g.admin == from_identity && version >= g.version && !g.left {
                g.left = true;
                let _ = store.put_group(&g);
                drop(store);
                inner.emit(EngineEvent::GroupChanged { group: id });
            }
        }
        _ => {}
    }
}

impl Engine {
    /// Мои группы (и те, из которых я вышел, — переписка в них остаётся).
    pub fn groups(&self) -> Result<Vec<GroupInfo>> {
        let devices = self.inner.devices();
        let me = devices.person;
        let store = self.inner.store.lock().expect("store");
        let by_identity: HashMap<[u8; 32], ContactId> =
            store.contacts()?.into_iter().map(|c| (c.peer, c.id)).collect();
        let mut out = Vec::new();
        for g in store.groups()? {
            let muted = store.setting(&crate::mute_key(g.id))?.is_some_and(|v| v.first() == Some(&1));
            out.push(GroupInfo {
                id: g.id,
                name: g.name.clone(),
                // Составом распоряжается главное устройство создателя.
                admin: g.admin == me && devices.main,
                joining: g.version == 0,
                left: g.left,
                timer: g.timer,
                unread: unread_in(&store, g.id)?,
                muted,
                added_at: g.added_at,
                members: g
                    .members
                    .iter()
                    .enumerate()
                    .filter(|(i, m)| !g.members[..*i].iter().any(|x| x.identity == m.identity))
                    .map(|(_, m)| MemberInfo {
                        identity: m.identity,
                        nick: m.nick.clone(),
                        me: m.identity == me,
                        admin: m.identity == g.admin,
                        contact: by_identity.get(&m.identity).copied(),
                    })
                    .collect(),
                invited: g.invited.iter().map(|(c, _)| *c).collect(),
            });
        }
        Ok(out)
    }

    /// Это группа (а не контакт)?
    pub fn is_group(&self, id: ContactId) -> bool {
        self.inner.store.lock().expect("store").group(id).ok().flatten().is_some()
    }

    /// Куда меня позвали.
    pub fn group_invites(&self) -> Result<Vec<GroupInviteInfo>> {
        let store = self.inner.store.lock().expect("store");
        let mut out = Vec::new();
        for i in store.group_invites()? {
            let from_name = store.contact(i.from)?.map(|c| c.name).unwrap_or_default();
            out.push(GroupInviteInfo { group: i.group, name: i.name, from: i.from, from_name, at: i.at });
        }
        Ok(out)
    }

    /// Новая группа, я — создатель и пока единственный участник.
    pub fn create_group(&self, name: &str, nick: &str) -> Result<ContactId> {
        if !self.inner.devices().main {
            return Err(EngineError::NotMain);
        }
        let name = clean(name, payload::MAX_GROUP_NAME, "");
        if name.is_empty() {
            return Err(EngineError::Empty);
        }
        let me = self.identity_key();
        let t = now();
        let sender = GroupSender::new();
        let key = sender.session_key().to_vec();
        let nick = clean(nick, payload::MAX_NICK, "?");
        let receiver = GroupReceiver::from_key(&key)?;
        // (на главном ключ личности и есть ключ человека)
        let g = Group {
            id: ContactId::random(),
            name,
            admin: me,
            via: None,
            version: 1,
            secret: GroupSecret::generate(),
            previous: None,
            relays: self.inner.invite_relays(),
            timer: self.inner.new_chat_timer(),
            nick: nick.clone(),
            members: vec![Member { identity: me, nick, key, receiver }],
            sender,
            added_at: t,
            synced_until: t,
            left: false,
            invited: Vec::new(),
        };
        self.inner.store.lock().expect("store").put_group(&g)?;
        let id = g.id;
        group_changed(&self.inner, &g);
        spawn_peer(&self.inner, id, PeerState::Group(Box::new(g)));
        Ok(id)
    }

    /// Позвать контакт в группу (только создатель).
    pub async fn invite_to_group(&self, group: ContactId, contact: ContactId) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(group, Cmd::GroupInvite { contact, reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Согласиться: создатель добавит меня и пришлёт состав.
    pub async fn accept_group_invite(&self, group: ContactId, nick: &str) -> Result<()> {
        if !self.inner.devices().main {
            return Err(EngineError::NotMain);
        }
        let (invite, admin) = {
            let store = self.inner.store.lock().expect("store");
            let invite = store.group_invites()?.into_iter().find(|i| i.group == group).ok_or(EngineError::UnknownContact)?;
            let contact = store.contact(invite.from)?.ok_or(EngineError::UnknownContact)?;
            (invite, contact.peer)
        };
        let t = now();
        let sender = GroupSender::new();
        let key = sender.session_key().to_vec();
        let nick = clean(nick, payload::MAX_NICK, "?");
        let g = Group {
            id: group,
            name: invite.name.clone(),
            admin,
            via: Some(invite.from),
            version: 0,
            secret: GroupSecret::generate(),
            previous: None,
            relays: Vec::new(),
            timer: 0,
            nick: nick.clone(),
            members: Vec::new(),
            sender,
            added_at: t,
            synced_until: t,
            left: false,
            invited: Vec::new(),
        };
        {
            let mut store = self.inner.store.lock().expect("store");
            // Был в ней раньше и вышел — старую переписку убираем, начинаем заново.
            if store.group(group)?.is_some() {
                store.delete_group(group)?;
            }
            store.put_group(&g)?;
            store.delete_group_invite(group)?;
        }
        self.peer_cmd(invite.from, Cmd::Control { payload: payload::group_join(&group.0, &nick, &key) }).await?;
        self.inner.emit(EngineEvent::GroupChanged { group });
        Ok(())
    }

    /// Отказаться от приглашения (создатель узнает).
    pub async fn decline_group_invite(&self, group: ContactId) -> Result<()> {
        let invite = {
            let store = self.inner.store.lock().expect("store");
            let invite = store.group_invites()?.into_iter().find(|i| i.group == group).ok_or(EngineError::UnknownContact)?;
            store.delete_group_invite(group)?;
            invite
        };
        let _ = self.peer_cmd(invite.from, Cmd::Control { payload: payload::group_leave(&group.0) }).await;
        self.inner.emit(EngineEvent::GroupChanged { group });
        Ok(())
    }

    /// Убрать участника (только создатель). Секрет группы меняется.
    pub async fn remove_from_group(&self, group: ContactId, identity: [u8; 32]) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.peer_cmd(group, Cmd::GroupRemove { identity, reply }).await?;
        rx.await.map_err(|_| EngineError::Stopped)?
    }

    /// Выйти из группы. Создатель, выходя, распускает её: всем уходит «группы больше нет».
    pub async fn leave_group(&self, group: ContactId) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        if self.peer_cmd(group, Cmd::GroupLeave { reply }).await.is_ok() {
            return rx.await.map_err(|_| EngineError::Stopped)?;
        }
        // Задачи нет: я ещё жду состав или уже вышел.
        let g = self.inner.store.lock().expect("store").group(group)?.ok_or(EngineError::UnknownContact)?;
        if let (false, Some(via)) = (g.left, g.via) {
            let mut g = g;
            g.left = true;
            self.inner.store.lock().expect("store").put_group(&g)?;
            let _ = self.peer_cmd(via, Cmd::Control { payload: payload::group_leave(&group.0) }).await;
            self.inner.emit(EngineEvent::GroupChanged { group });
        }
        Ok(())
    }

    /// Удалить группу у себя вместе с перепиской (если ещё в ней — сначала выйти).
    pub async fn delete_group(&self, group: ContactId) -> Result<()> {
        self.leave_group(group).await?;
        let handle = self.inner.peers.lock().expect("peers").remove(&group);
        if let Some(h) = handle {
            h.task.abort();
            let _ = h.task.await;
        }
        self.inner.tell_own(&crate::device::ToOwn::Deleted { chat: group });
        let mut store = self.inner.store.lock().expect("store");
        store.delete_group(group)?;
        let _ = store.set_setting(&crate::read_key(group), &[]);
        let _ = store.set_setting(&crate::mute_key(group), &[]);
        drop(store);
        self.inner.emit(EngineEvent::GroupChanged { group });
        Ok(())
    }
}
