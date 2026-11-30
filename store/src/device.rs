//! Несколько устройств в хранилище: мои устройства и контакты, которые ждут
//! первого сообщения на только что привязанном устройстве.

use opal_core::{Conversation, Role};

use crate::codec::{Reader, Writer};
use crate::{read_relays, write_relays, ContactId, Db, Delivery, Message, MessageMeta, Result, Store, StoreError};

pub(crate) const KIND_OWN: u8 = 9;
pub(crate) const KIND_STUB: u8 = 10;

/// Другое устройство собеседника и моя сессия с ним.
pub struct PeerDevice {
    pub identity: [u8; 32],
    pub conversation: Conversation,
}

/// Другое моё устройство.
pub struct OwnDevice {
    pub identity: [u8; 32],
    /// Как его назвали при привязке («Ноутбук»).
    pub name: String,
    pub added_at: u64,
    /// Его запасной ключ — чтобы представить устройство новым контактам.
    /// Нули — ещё не прислало (только что привязали).
    pub fallback: [u8; 32],
    pub conversation: Conversation,
}

/// Мои устройства. Записи нет, пока устройство одно.
pub struct OwnDevices {
    /// Ключ личности главного устройства — ключ человека (код безопасности).
    pub person: [u8; 32],
    /// Это устройство — главное.
    pub main: bool,
    /// Секрет «своего» адреса, на котором мои устройства переписываются между собой.
    pub secret: [u8; 32],
    /// Мой запасной ключ: по нему устройства собеседников открывают со мной сессии.
    pub fallback: [u8; 32],
    pub relays: Vec<String>,
    pub synced_until: u64,
    pub devices: Vec<OwnDevice>,
    /// Это устройство отвязали с главного.
    pub removed: bool,
}

/// Контакт, присланный главным устройством: ждём «привет» от устройства собеседника.
pub struct ContactStub {
    pub id: ContactId,
    pub name: String,
    pub relays: Vec<String>,
    pub peer_relays: Vec<String>,
    pub added_at: u64,
    pub timer: u32,
    pub secret: [u8; 32],
    pub role: Role,
    /// Ключ человека-собеседника.
    pub peer: [u8; 32],
}

const OWN_ID: &[u8] = b"own-devices";

impl Store {
    pub fn own_devices(&self) -> Result<Option<OwnDevices>> {
        let Some(p) = self.db().get(KIND_OWN, &self.keys.tag(b"own", OWN_ID))? else { return Ok(None) };
        let mut r = Reader::new(&p, 1)?;
        let person = r.array()?;
        let main = r.u8()? == 1;
        let secret = r.array()?;
        let fallback = r.array()?;
        let relays = read_relays(&mut r)?;
        let synced_until = r.u64()?;
        let removed = r.u8()? == 1;
        let n = r.u8()? as usize;
        let mut devices = Vec::with_capacity(n);
        for _ in 0..n {
            let identity = r.array()?;
            let name = r.string()?;
            let added_at = r.u64()?;
            let fallback = r.array()?;
            let conversation = Conversation::import(r.bytes()?, &self.keys.pickle)?;
            devices.push(OwnDevice { identity, name, added_at, fallback, conversation });
        }
        r.end()?;
        Ok(Some(OwnDevices { person, main, secret, fallback, relays, synced_until, devices, removed }))
    }

    pub fn put_own_devices(&self, o: &OwnDevices) -> Result<()> {
        if o.devices.len() >= opal_core::device::MAX_DEVICES {
            return Err(StoreError::Corrupt);
        }
        let mut w = Writer::new(1);
        w.raw(&o.person).u8(u8::from(o.main)).raw(&o.secret).raw(&o.fallback);
        write_relays(&mut w, &o.relays);
        w.u64(o.synced_until).u8(u8::from(o.removed)).u8(o.devices.len() as u8);
        for d in &o.devices {
            w.raw(&d.identity).str(&d.name).u64(d.added_at).raw(&d.fallback).bytes(&d.conversation.export(&self.keys.pickle));
        }
        self.db().put(KIND_OWN, &self.keys.tag(b"own", OWN_ID), &w.finish())
    }

    pub fn delete_own_devices(&self) -> Result<()> {
        self.db().delete(KIND_OWN, &self.keys.tag(b"own", OWN_ID))
    }

    pub fn put_contact_stub(&self, s: &ContactStub) -> Result<()> {
        let mut w = Writer::new(1);
        w.raw(&s.id.0).str(&s.name).u64(s.added_at).u32(s.timer).raw(&s.secret).u8(s.role.to_byte()).raw(&s.peer);
        write_relays(&mut w, &s.relays);
        write_relays(&mut w, &s.peer_relays);
        self.db().put(KIND_STUB, &self.keys.tag(b"stub", &s.id.0), &w.finish())
    }

    pub fn contact_stubs(&self) -> Result<Vec<ContactStub>> {
        let mut out = Vec::new();
        for (_, p) in self.db().all(KIND_STUB)? {
            let mut r = Reader::new(&p, 1)?;
            let id = ContactId(r.array()?);
            let name = r.string()?;
            let added_at = r.u64()?;
            let timer = r.u32()?;
            let secret = r.array()?;
            let role = Role::from_byte(r.u8()?).ok_or(StoreError::Corrupt)?;
            let peer = r.array()?;
            let relays = read_relays(&mut r)?;
            let peer_relays = read_relays(&mut r)?;
            r.end()?;
            out.push(ContactStub { id, name, relays, peer_relays, added_at, timer, secret, role, peer });
        }
        out.sort_by_key(|s| (s.added_at, s.id));
        Ok(out)
    }

    pub fn delete_contact_stub(&self, id: ContactId) -> Result<()> {
        self.db().delete(KIND_STUB, &self.keys.tag(b"stub", &id.0))
    }

    /// Событие в очередь без записи контакта (свой канал устройств, привязка).
    pub fn queue_raw(&mut self, chat: ContactId, at: u64, event_json: &str) -> Result<()> {
        let mut n = [0u8; 8];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut n);
        let seq = -((i64::from_be_bytes(n) & i64::MAX).max(2));
        self.db().put_outbox(chat, seq, at, 0, 1, event_json)
    }

    /// Копия моего сообщения, отправленного с другого моего устройства. Уже
    /// записанное (по событию) не дублируется. Возвращает новое сообщение.
    pub fn record_copy(&mut self, chat: ContactId, event_id: &[u8; 32], at: u64, text: &str, meta: MessageMeta) -> Result<Option<Message>> {
        if self.find_by_event(chat, event_id, true)?.is_some() {
            return Ok(None);
        }
        let tx = self.conn.transaction()?;
        let msg = {
            let db = Db { conn: &tx, keys: &self.keys };
            db.mark_seen(event_id)?;
            let meta = MessageMeta { event_id: Some(*event_id), ..meta };
            let msg = db.add_message(chat, true, at, Delivery::Sent, text, meta)?;
            db.own_media(&msg)?;
            msg
        };
        tx.commit()?;
        Ok(Some(msg))
    }

    /// Правка моего сообщения, сделанная на другом моём устройстве.
    pub fn apply_copy_edit(&mut self, chat: ContactId, target: &[u8; 32], text: &str) -> Result<Option<Message>> {
        let Some(mut m) = self.find_by_event(chat, target, true)? else { return Ok(None) };
        if m.timer.is_some() {
            return Ok(None);
        }
        m.text = text.to_string();
        m.edited = true;
        self.db().rewrite_message(&m)?;
        Ok(Some(m))
    }

    /// «Удалить у всех» с другого моего устройства — стираю и у себя.
    pub fn apply_copy_delete(&mut self, chat: ContactId, target: &[u8; 32]) -> Result<Option<i64>> {
        let Some(m) = self.find_by_event(chat, target, true)? else { return Ok(None) };
        self.db().erase(m.seq, &[], m.media.as_ref())?;
        Ok(Some(m.seq))
    }
}
