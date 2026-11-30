//! Группы в хранилище: состав, секреты, ключи отправителей, приглашения.
//!
//! Переписка группы лежит в той же таблице сообщений, под идентификатором группы
//! (он случайный, как у контакта, и с контактами не пересекается). У входящих
//! сообщений группы есть автор — ключ личности участника.

use opal_core::group::{GroupReceiver, GroupSecret, GroupSender};
use rusqlite::params;

use crate::codec::{Reader, Writer};
use crate::{read_relays, write_relays, ContactId, Db, Delivery, Message, MessageMeta, Result, Store, StoreError, KIND_MEDIA, KIND_OUTBOX};

pub(crate) const KIND_GROUP: u8 = 7;
pub(crate) const KIND_GROUP_INVITE: u8 = 8;

/// Участник группы.
pub struct Member {
    /// Ключ личности (как в коде безопасности пары).
    pub identity: [u8; 32],
    /// Имя, которое участник сам выбрал для группы.
    pub nick: String,
    /// Ключ его сессии отправителя — создатель пересылает его новым участникам.
    pub key: Vec<u8>,
    pub receiver: GroupReceiver,
}

/// Группа, в которой я состою (или состоял).
pub struct Group {
    pub id: ContactId,
    pub name: String,
    /// Ключ личности создателя: только он меняет состав и секрет.
    pub admin: [u8; 32],
    /// Контакт-создатель, через которого приходит состав (у самого создателя — нет).
    pub via: Option<ContactId>,
    /// Номер состава: растёт с каждой переменой. Старые составы не принимаются.
    pub version: u32,
    pub secret: GroupSecret,
    /// Прежний секрет и до какого момента читать его адреса (опоздавшие сообщения).
    pub previous: Option<(GroupSecret, u64)>,
    pub relays: Vec<String>,
    /// Исчезающие сообщения в группе (ставит создатель), 0 — выключено.
    pub timer: u32,
    /// Моё имя в группе.
    pub nick: String,
    /// Все участники, включая меня.
    pub members: Vec<Member>,
    pub sender: GroupSender,
    pub added_at: u64,
    pub synced_until: u64,
    /// Я вышел или меня удалили: переписка остаётся, связи с группой нет.
    pub left: bool,
    /// У создателя: кого позвали, а он ещё не ответил (контакт, когда).
    pub invited: Vec<(ContactId, u64)>,
}

impl Group {
    pub fn member(&self, identity: &[u8; 32]) -> Option<&Member> {
        self.members.iter().find(|m| &m.identity == identity)
    }

    /// Чья это сессия отправителя.
    pub fn member_by_session(&mut self, session: &[u8; 32]) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| &m.receiver.session_id() == session)
    }
}

/// Меня позвали в группу; жду моего ответа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInvite {
    pub group: ContactId,
    pub name: String,
    /// Через какой контакт позвали (он и есть создатель).
    pub from: ContactId,
    pub at: u64,
}

impl Store {
    pub fn put_group(&self, g: &Group) -> Result<()> {
        self.db().put_group(g)
    }

    pub fn group(&self, id: ContactId) -> Result<Option<Group>> {
        self.db().get(KIND_GROUP, &self.keys.tag(b"group", &id.0))?.map(|p| self.decode_group(&p)).transpose()
    }

    /// Все группы, по времени вступления.
    pub fn groups(&self) -> Result<Vec<Group>> {
        let mut out = self.db().all(KIND_GROUP)?.into_iter().map(|(_, p)| self.decode_group(&p)).collect::<Result<Vec<_>>>()?;
        out.sort_by_key(|g| (g.added_at, g.id));
        Ok(out)
    }

    /// Удаляет группу у себя вместе с перепиской и очередью.
    pub fn delete_group(&mut self, id: ContactId) -> Result<()> {
        let chat = self.keys.tag(b"chat", &id.0);
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![KIND_GROUP, self.keys.tag(b"group", &id.0).to_vec()])?;
        tx.execute("DELETE FROM messages WHERE chat = ?1", [chat.to_vec()])?;
        tx.execute("DELETE FROM parts WHERE chat = ?1", [chat.to_vec()])?;
        {
            let db = Db { conn: &tx, keys: &self.keys };
            for kind in [KIND_MEDIA, KIND_OUTBOX] {
                for (row, plain) in db.all(kind)? {
                    if plain.get(1..17) == Some(&id.0[..]) {
                        tx.execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![kind, row])?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Входящее сообщение группы. `tag` — метка «сессия и номер в храповике»:
    /// одно и то же сообщение, переупакованное в новое событие, ляжет один раз.
    /// `None` — повтор (событие всё равно помечается обработанным).
    pub fn record_group_incoming(
        &mut self,
        g: &Group,
        event_id: &[u8; 32],
        tag: &[u8; 32],
        at: u64,
        text: &str,
        meta: MessageMeta,
    ) -> Result<Option<Message>> {
        let tx = self.conn.transaction()?;
        let msg = {
            let db = Db { conn: &tx, keys: &self.keys };
            db.mark_seen(event_id)?;
            if db.mark_seen(tag)? {
                db.put_group(g)?;
                let meta = MessageMeta { event_id: Some(*event_id), ..meta };
                let msg = db.add_message(g.id, false, at, Delivery::Received, text, meta)?;
                db.own_media(&msg)?;
                Some(msg)
            } else {
                None
            }
        };
        tx.commit()?;
        Ok(msg)
    }

    /// Участник поправил своё сообщение. Правится, только если автор тот же.
    pub fn apply_group_edit(&mut self, g: &Group, command_event: &[u8; 32], target: &[u8; 32], author: &[u8; 32], text: &str) -> Result<Option<Message>> {
        let found = self.find_by_event(g.id, target, false)?;
        let tx = self.conn.transaction()?;
        let edited = {
            let db = Db { conn: &tx, keys: &self.keys };
            db.mark_seen(command_event)?;
            match found {
                Some(mut m) if m.author.as_ref() == Some(author) && m.timer.is_none() => {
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

    /// Участник удалил своё сообщение у всех (событие `target`). Чужое не трогаем.
    /// Ещё не пришедшее помечаем виденным, чтобы оно не появилось позже.
    /// Возвращает номер стёртого.
    pub fn apply_group_delete(
        &mut self,
        g: &Group,
        command_event: &[u8; 32],
        target: &[u8; 32],
        author: &[u8; 32],
        media: Option<&[u8; 16]>,
    ) -> Result<Option<i64>> {
        let found = self.find_by_event(g.id, target, false)?;
        let tx = self.conn.transaction()?;
        let erased = {
            let db = Db { conn: &tx, keys: &self.keys };
            db.mark_seen(command_event)?;
            match found {
                Some(m) if m.author.as_ref() == Some(author) => {
                    db.erase(m.seq, &[], m.media.as_ref())?;
                    Some(m.seq)
                }
                Some(_) => None,
                None => {
                    db.mark_seen(target)?;
                    if let Some(media) = media {
                        db.forget_media(media)?;
                    }
                    None
                }
            }
        };
        tx.commit()?;
        Ok(erased)
    }

    /// Участник группы просит части моего файла заново: части — в очередь,
    /// просьба — виденной, всё вместе.
    pub fn queue_group_resend(&mut self, group: ContactId, command_event: &[u8; 32], seq: i64, at: u64, items: &[(u32, String)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let db = Db { conn: &tx, keys: &self.keys };
            db.mark_seen(command_event)?;
            for (part, event) in items {
                db.put_outbox(group, seq, at, *part, 1, event)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // --- Приглашения в группы ---

    pub fn put_group_invite(&self, i: &GroupInvite) -> Result<()> {
        let mut w = Writer::new(1);
        w.raw(&i.group.0).str(&i.name).raw(&i.from.0).u64(i.at);
        self.db().put(KIND_GROUP_INVITE, &self.keys.tag(b"group-invite", &i.group.0), &w.finish())
    }

    pub fn group_invites(&self) -> Result<Vec<GroupInvite>> {
        let mut out = Vec::new();
        for (_, plain) in self.db().all(KIND_GROUP_INVITE)? {
            let mut r = Reader::new(&plain, 1)?;
            let i = GroupInvite { group: ContactId(r.array()?), name: r.string()?, from: ContactId(r.array()?), at: r.u64()? };
            r.end()?;
            out.push(i);
        }
        out.sort_by_key(|i| (i.at, i.group));
        Ok(out)
    }

    pub fn delete_group_invite(&self, group: ContactId) -> Result<()> {
        self.conn.execute(
            "DELETE FROM records WHERE kind = ?1 AND id = ?2",
            params![KIND_GROUP_INVITE, self.keys.tag(b"group-invite", &group.0).to_vec()],
        )?;
        Ok(())
    }

    fn decode_group(&self, plain: &[u8]) -> Result<Group> {
        let mut r = Reader::new(plain, 1)?;
        let id = ContactId(r.array()?);
        let name = r.string()?;
        let admin = r.array()?;
        let via = if r.u8()? == 1 { Some(ContactId(r.array()?)) } else { None };
        let version = r.u32()?;
        let secret = GroupSecret::from_bytes(r.array()?);
        let previous = if r.u8()? == 1 { Some((GroupSecret::from_bytes(r.array()?), r.u64()?)) } else { None };
        let relays = read_relays(&mut r)?;
        let timer = r.u32()?;
        let nick = r.string()?;
        let n = r.u32()?;
        let mut members = Vec::with_capacity(n.min(256) as usize);
        for _ in 0..n {
            let identity = r.array()?;
            let nick = r.string()?;
            let key = r.bytes()?.to_vec();
            let pickled = std::str::from_utf8(r.bytes()?).map_err(|_| StoreError::Corrupt)?;
            let receiver = GroupReceiver::import(pickled, &self.keys.pickle)?;
            members.push(Member { identity, nick, key, receiver });
        }
        let pickled = std::str::from_utf8(r.bytes()?).map_err(|_| StoreError::Corrupt)?;
        let sender = GroupSender::import(pickled, &self.keys.pickle)?;
        let added_at = r.u64()?;
        let synced_until = r.u64()?;
        let left = r.u8()? == 1;
        let k = r.u32()?;
        let mut invited = Vec::with_capacity(k.min(256) as usize);
        for _ in 0..k {
            invited.push((ContactId(r.array()?), r.u64()?));
        }
        r.end()?;
        Ok(Group { id, name, admin, via, version, secret, previous, relays, timer, nick, members, sender, added_at, synced_until, left, invited })
    }
}

impl Db<'_> {
    pub(crate) fn put_group(&self, g: &Group) -> Result<()> {
        let mut w = Writer::new(1);
        w.raw(&g.id.0).str(&g.name).raw(&g.admin);
        match g.via {
            Some(c) => w.u8(1).raw(&c.0),
            None => w.u8(0),
        };
        w.u32(g.version).raw(g.secret.as_bytes());
        match &g.previous {
            Some((s, until)) => w.u8(1).raw(s.as_bytes()).u64(*until),
            None => w.u8(0),
        };
        write_relays(&mut w, &g.relays);
        w.u32(g.timer).str(&g.nick).u32(g.members.len() as u32);
        for m in &g.members {
            w.raw(&m.identity).str(&m.nick).bytes(&m.key).bytes(m.receiver.export(&self.keys.pickle).as_bytes());
        }
        w.bytes(g.sender.export(&self.keys.pickle).as_bytes());
        w.u64(g.added_at).u64(g.synced_until).u8(u8::from(g.left)).u32(g.invited.len() as u32);
        for (c, at) in &g.invited {
            w.raw(&c.0).u64(*at);
        }
        self.put(KIND_GROUP, &self.keys.tag(b"group", &g.id.0), &w.finish())
    }
}
