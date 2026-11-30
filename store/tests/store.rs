//! Хранилище: ключи и PIN, переписка после перезапуска, и что видно в украденном файле.

use std::path::PathBuf;

use opal_core::{Identity, Invite};
use opal_store::{Contact, ContactId, Delivery, KdfParams, MediaInfo, MediaKind, MediaOwner, MessageMeta, PendingRecord, Store, StoreError, MEDIA_CHUNK};

const NOW: u64 = 1_800_000_000;
const DEVICE: [u8; 32] = [11; 32];
const FAST: KdfParams = KdfParams::INSECURE_FAST;

/// Временный файл в системной папке (в пути у пользователя может быть кириллица — так и проверяем).
struct TempDb(PathBuf);

impl TempDb {
    fn new(name: &str) -> Self {
        // Часы Windows грубые: параллельные тесты получили бы одно имя. Счётчик + номер процесса.
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        Self(std::env::temp_dir().join(format!("opal-test-{name}-{}-{n}-{t}.db", std::process::id())))
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let mut p = self.0.clone().into_os_string();
            p.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(p));
        }
    }
}

/// Две стороны познакомились: у каждой — свой контакт с разговором.
fn pair() -> (Identity, Contact, Identity, Contact) {
    let mut alice = Identity::generate();
    let bob = Identity::generate();
    let relays = vec!["wss://relay.example.org".to_string()];
    let (invite, pending) = alice.create_invite(relays.clone(), NOW, 3600).unwrap();
    let (b_conv, first) = bob.accept_invite(&Invite::parse(&invite.to_text().unwrap()).unwrap(), b"hi", NOW).unwrap();
    let (a_conv, _) = alice.complete_invite(&pending, &first.body, NOW).unwrap();
    let a_contact =
        Contact::new(ContactId::random(), "Боб с работы".into(), relays.clone(), NOW, a_conv);
    let b_contact = Contact::new(ContactId::random(), "Алиса".into(), relays, NOW, b_conv);
    (alice, a_contact, bob, b_contact)
}

#[test]
fn device_key_and_pin_are_both_required() {
    let db = TempDb::new("keys");
    assert!(matches!(Store::open(&db.0, &DEVICE, None), Err(StoreError::NotFound)));
    drop(Store::create(&db.0, &DEVICE, Some("2468"), FAST).unwrap());
    assert!(Store::exists(&db.0));
    assert!(Store::has_pin(&db.0).unwrap());
    assert!(matches!(Store::create(&db.0, &DEVICE, None, FAST), Err(StoreError::AlreadyExists)));

    assert!(Store::open(&db.0, &DEVICE, Some("2468")).is_ok());
    assert!(matches!(Store::open(&db.0, &DEVICE, Some("2469")), Err(StoreError::WrongKey)));
    assert!(matches!(Store::open(&db.0, &DEVICE, None), Err(StoreError::WrongKey)));
    assert!(matches!(Store::open(&db.0, &[12; 32], Some("2468")), Err(StoreError::WrongKey)), "PIN без ключа устройства бесполезен");
}

#[test]
fn pin_can_be_changed_and_removed() {
    let db = TempDb::new("pin");
    let mut store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    store.set_setting("route", b"obfs4").unwrap();
    assert!(!Store::has_pin(&db.0).unwrap());

    assert!(matches!(store.change_pin(&DEVICE, Some("0000"), Some("1111")), Err(StoreError::WrongKey)));
    store.change_pin(&DEVICE, None, Some("1111")).unwrap();
    drop(store);
    assert!(Store::has_pin(&db.0).unwrap());
    assert!(matches!(Store::open(&db.0, &DEVICE, None), Err(StoreError::WrongKey)));

    let mut store = Store::open(&db.0, &DEVICE, Some("1111")).unwrap();
    assert_eq!(store.setting("route").unwrap().unwrap().as_slice(), b"obfs4", "данные не перешифровываются");
    store.change_pin(&DEVICE, Some("1111"), None).unwrap();
    drop(store);
    assert!(Store::open(&db.0, &DEVICE, None).is_ok());
}

#[test]
fn conversation_continues_after_restart() {
    let db_a = TempDb::new("alice");
    let db_b = TempDb::new("bob");
    let (alice, mut a_contact, _bob, mut b_contact) = pair();
    {
        let a = Store::create(&db_a.0, &DEVICE, None, FAST).unwrap();
        let b = Store::create(&db_b.0, &DEVICE, None, FAST).unwrap();
        a.save_identity(&alice).unwrap();
        // Пишем, сохраняем разговор после каждого шага — как будет делать приложение.
        let p = a_contact.conversation.encrypt("до перезапуска".as_bytes(), NOW).unwrap();
        a.put_contact(&a_contact).unwrap();
        a.add_message(a_contact.id, true, NOW, Delivery::Sent, "до перезапуска").unwrap();
        let text = b_contact.conversation.decrypt(&p.body).unwrap();
        b.put_contact(&b_contact).unwrap();
        b.add_message(b_contact.id, false, NOW, Delivery::Received, std::str::from_utf8(&text).unwrap()).unwrap();
    }

    // «Перезапуск»: всё загружается из файлов.
    let a = Store::open(&db_a.0, &DEVICE, None).unwrap();
    let b = Store::open(&db_b.0, &DEVICE, None).unwrap();
    let restored = a.load_identity().unwrap().unwrap();
    assert_eq!(restored.identity_key(), alice.identity_key());
    let mut a_contacts = a.contacts().unwrap();
    let mut b_contact = b.contact(b_contact.id).unwrap().unwrap();
    assert_eq!(a_contacts.len(), 1);
    let a_contact = &mut a_contacts[0];
    assert_eq!(a_contact.name, "Боб с работы");
    assert_eq!(a_contact.relays, vec!["wss://relay.example.org".to_string()]);

    let p = a_contact.conversation.encrypt("после перезапуска".as_bytes(), NOW + 5).unwrap();
    assert_eq!(b_contact.conversation.decrypt(&p.body).unwrap(), "после перезапуска".as_bytes());
    let history = b.messages(b_contact.id, None, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].text, "до перезапуска");
    assert_eq!(history[0].state, Delivery::Received);
}

#[test]
fn messages_page_update_and_delete() {
    let db = TempDb::new("msgs");
    let mut store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    let (_, a_contact, _, b_contact) = pair();
    store.put_contact(&a_contact).unwrap();
    store.put_contact(&b_contact).unwrap();
    for i in 0..25 {
        store.add_message(a_contact.id, i % 2 == 0, NOW + i, Delivery::Sending, &format!("m{i}")).unwrap();
    }
    store.add_message(b_contact.id, false, NOW, Delivery::Received, "другой чат").unwrap();

    let last = store.messages(a_contact.id, None, 10).unwrap();
    assert_eq!(last.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), (15..25).map(|i| format!("m{i}")).collect::<Vec<_>>());
    let older = store.messages(a_contact.id, Some(last[0].seq), 10).unwrap();
    assert_eq!(older.last().unwrap().text, "m14");

    store.set_delivery(a_contact.id, last[9].seq, Delivery::Sent).unwrap();
    assert_eq!(store.messages(a_contact.id, None, 1).unwrap()[0].state, Delivery::Sent);
    // Сообщение другого контакта через этот контакт не изменить.
    let other = store.messages(b_contact.id, None, 1).unwrap()[0].seq;
    assert!(matches!(store.set_delivery(a_contact.id, other, Delivery::Failed), Err(StoreError::NotFound)));

    store.delete_contact(a_contact.id).unwrap();
    assert!(store.contact(a_contact.id).unwrap().is_none());
    assert!(store.messages(a_contact.id, None, 100).unwrap().is_empty());
    assert_eq!(store.messages(b_contact.id, None, 100).unwrap().len(), 1);
}

#[test]
fn pending_invite_becomes_contact() {
    let db = TempDb::new("pending");
    let mut store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    let mut alice = Identity::generate();
    let relays = vec!["wss://relay.example.org".to_string()];
    let (invite, pending) = alice.create_invite(relays.clone(), NOW, 3600).unwrap();
    store.save_identity(&alice).unwrap();
    let id = ContactId::random();
    store.put_pending(&PendingRecord { id, name: "для Боба".into(), relays: relays.clone(), created_at: NOW, invite: pending }).unwrap();
    drop(alice);

    // Перезапуск между показом приглашения и ответом.
    let mut alice = store.load_identity().unwrap().unwrap();
    let waiting = store.pending_invites().unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].name, "для Боба");
    let (_, first) = Identity::generate().accept_invite(&invite, b"hi", NOW).unwrap();
    let (conv, _) = alice.complete_invite(&waiting[0].invite, &first.body, NOW).unwrap();

    let contact = Contact::new(id, waiting[0].name.clone(), relays, NOW, conv);
    let msg = store.complete_pending(&contact, &alice, &[5u8; 32], NOW, "hi").unwrap();
    assert!(store.pending_invites().unwrap().is_empty());
    assert_eq!(store.contacts().unwrap()[0].id, id);
    assert_eq!(msg.state, Delivery::Received);
    assert!(store.is_seen(&[5u8; 32]).unwrap());
    assert_eq!(store.messages(id, None, 10).unwrap(), vec![msg]);
}

#[test]
fn seen_events_survive_restart() {
    let db = TempDb::new("seen");
    let store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    let ev = [77u8; 32];
    assert!(store.mark_seen(&ev).unwrap());
    assert!(!store.mark_seen(&ev).unwrap());
    drop(store);
    let store = Store::open(&db.0, &DEVICE, None).unwrap();
    assert!(store.is_seen(&ev).unwrap());
    assert!(!store.is_seen(&[78u8; 32]).unwrap());
}

#[test]
fn stolen_file_reveals_nothing() {
    let db = TempDb::new("stolen");
    let store = Store::create(&db.0, &DEVICE, Some("2468"), FAST).unwrap();
    let (alice, a_contact, bob, _) = pair();
    store.save_identity(&alice).unwrap();
    store.put_contact(&a_contact).unwrap();
    store.add_message(a_contact.id, true, NOW, Delivery::Sent, "встречаемся у фонтана в семь").unwrap();
    let event_id = [0xAB; 32];
    store.mark_seen(&event_id).unwrap();
    store.set_setting("last_route", b"snowflake").unwrap();
    drop(store);

    let raw = std::fs::read(&db.0).unwrap();
    let contains = |needle: &[u8]| raw.windows(needle.len()).any(|w| w == needle);
    for secret in [
        "встречаемся у фонтана".as_bytes(),
        "Боб с работы".as_bytes(),
        b"relay.example.org",
        b"snowflake",
        b"last_route",
        &a_contact.id.0,
        a_contact.id.to_hex().as_bytes(),
        &event_id,
        &alice.identity_key(),
        &bob.identity_key(),
        &NOW.to_be_bytes(),
    ] {
        assert!(!contains(secret), "в файле нашлось: {:?}", String::from_utf8_lossy(secret));
    }
}

#[test]
fn wipe_destroys_the_key_and_the_file() {
    let db = TempDb::new("wipe");
    let store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    store.set_setting("x", b"y").unwrap();
    // Копия файла, снятая до уничтожения (например, резервная), остаётся
    // расшифровываемой — поэтому резервные копии Опал не делает.
    store.wipe().unwrap();
    assert!(!db.0.exists());
    assert!(matches!(Store::open(&db.0, &DEVICE, None), Err(StoreError::NotFound)));
}

#[test]
fn contact_id_hex_roundtrip() {
    let id = ContactId::random();
    assert_eq!(ContactId::from_hex(&id.to_hex()), Some(id));
    assert_eq!(ContactId::from_hex("zz"), None);
}

#[test]
fn outbox_keeps_events_until_done() {
    let db = TempDb::new("outbox");
    let mut store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    let (_, mut a_contact, _, mut b_contact) = pair();
    store.put_contact(&a_contact).unwrap();
    store.put_contact(&b_contact).unwrap();

    let p = a_contact.conversation.encrypt(b"one", NOW).unwrap();
    let m1 = store.record_outgoing(&a_contact, NOW, "one", r#"{"event":1}"#).unwrap();
    let m2 = store.record_outgoing(&a_contact, NOW + 1, "two", r#"{"event":2}"#).unwrap();
    assert_eq!(m1.state, Delivery::Sending);
    drop(store);

    // После перезапуска очередь на месте, по порядку, и только этого контакта.
    let mut store = Store::open(&db.0, &DEVICE, None).unwrap();
    let q = store.outbox(a_contact.id).unwrap();
    assert_eq!(
        q.iter().map(|o| (o.seq, o.event_json.as_str())).collect::<Vec<_>>(),
        vec![(m1.seq, r#"{"event":1}"#), (m2.seq, r#"{"event":2}"#)]
    );
    assert!(store.outbox(b_contact.id).unwrap().is_empty());

    store.outbox_done(a_contact.id, m1.seq, Delivery::Sent).unwrap();
    assert_eq!(store.outbox(a_contact.id).unwrap().len(), 1);
    assert_eq!(store.messages(a_contact.id, None, 10).unwrap()[0].state, Delivery::Sent);

    // Входящее: сессия, сообщение и отметка события — вместе.
    let text = b_contact.conversation.decrypt(&p.body).unwrap();
    let got = store.record_incoming(&b_contact, &[9u8; 32], NOW, std::str::from_utf8(&text).unwrap()).unwrap();
    assert!(store.is_seen(&[9u8; 32]).unwrap());
    assert_eq!(store.messages(b_contact.id, None, 10).unwrap(), vec![got]);
}

#[test]
fn disappearing_messages_are_wiped_with_their_outbox() {
    let db = TempDb::new("expire");
    let (_, a_contact, _, _) = pair();
    let mut store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    store.put_contact(&a_contact).unwrap();
    let keep = store.add_message(a_contact.id, true, NOW, Delivery::Sent, "навсегда").unwrap();
    let soon = store
        .record_outgoing_with(&a_contact, NOW, "исчезну", r#"{"e":1}"#, MessageMeta { expires_at: NOW + 60, ..Default::default() })
        .unwrap();
    let later = store
        .record_outgoing_with(&a_contact, NOW, "", r#"{"e":2}"#, MessageMeta { expires_at: NOW + 3600, timer: Some(3600), ..Default::default() })
        .unwrap();
    assert_eq!(later.timer, Some(3600));

    let (gone, next) = store.expire(NOW + 59).unwrap();
    assert!(gone.is_empty());
    assert_eq!(next, Some(NOW + 60));

    let (gone, next) = store.expire(NOW + 60).unwrap();
    assert_eq!(gone, vec![(a_contact.id, soon.seq)]);
    assert_eq!(next, Some(NOW + 3600));
    let left = store.messages(a_contact.id, None, 10).unwrap();
    assert_eq!(left.iter().map(|m| m.seq).collect::<Vec<_>>(), vec![keep.seq, later.seq]);
    assert_eq!(left[1].timer, Some(3600), "служебная отметка пережила запись и чтение");
    // Неотправленное событие стёртого сообщения тоже ушло из очереди.
    assert_eq!(store.outbox(a_contact.id).unwrap().iter().map(|o| o.seq).collect::<Vec<_>>(), vec![later.seq]);

    // Таймер чата хранится в контакте.
    let mut c = store.contact(a_contact.id).unwrap().unwrap();
    assert_eq!(c.timer, 0);
    c.timer = 86400;
    store.put_contact(&c).unwrap();
    assert_eq!(store.contact(a_contact.id).unwrap().unwrap().timer, 86400);
}

#[test]
fn duress_pin_is_recognised_but_invisible() {
    let db = TempDb::new("duress");
    let mut store = Store::create(&db.0, &DEVICE, Some("2468"), FAST).unwrap();
    let before = rusqlite_meta(&db.0);
    assert!(matches!(store.set_duress_pin(&DEVICE, "0000", Some("1357")), Err(StoreError::WrongKey)), "нужен верный PIN");
    assert!(matches!(store.set_duress_pin(&DEVICE, "2468", Some("2468")), Err(StoreError::DuressSameAsPin)));
    store.set_duress_pin(&DEVICE, "2468", Some("1357")).unwrap();
    drop(store);
    let after = rusqlite_meta(&db.0);
    assert_eq!(before, after, "те же строки и длины: по файлу не видно, задан ли PIN под принуждением");

    assert!(Store::open(&db.0, &DEVICE, Some("2468")).is_ok());
    assert!(matches!(Store::open(&db.0, &DEVICE, Some("1357")), Err(StoreError::Duress)));
    assert!(matches!(Store::open(&db.0, &DEVICE, Some("9999")), Err(StoreError::WrongKey)));

    Store::destroy(&db.0).unwrap();
    assert!(!Store::exists(&db.0));
    // Новое пустое хранилище с тем же PIN, что ввели под принуждением.
    drop(Store::create(&db.0, &DEVICE, Some("1357"), FAST).unwrap());
    let s = Store::open(&db.0, &DEVICE, Some("1357")).unwrap();
    assert!(s.contacts().unwrap().is_empty());
}

/// Ключи и длины строк meta — то, что видно без ключей.
fn rusqlite_meta(path: &std::path::Path) -> Vec<(String, usize)> {
    let c = rusqlite::Connection::open(path).unwrap();
    let mut st = c.prepare("SELECT k, length(v) FROM meta ORDER BY k").unwrap();
    st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))).unwrap().map(Result::unwrap).collect()
}

fn media(size: u32) -> MediaInfo {
    MediaInfo { id: [5; 16], key: [6; 32], kind: MediaKind::Video, size, width: 720, height: 1280, duration_ms: 4200, thumb: b"thumb-jpeg".to_vec(), name: String::new() }
}

#[test]
fn media_parts_travel_and_vanish_with_the_message() {
    let db = TempDb::new("media");
    let (_, a_contact, _, b_contact) = pair();
    let mut store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    store.put_contact(&a_contact).unwrap();
    store.put_contact(&b_contact).unwrap();
    let info = media(MEDIA_CHUNK * 2 + 10);
    assert_eq!(info.chunks(), 3);

    // Исходящее: сообщение + 3 части в очереди, сами части остаются у отправителя.
    let parts: Vec<(String, Vec<u8>)> = (0..3).map(|i| (format!(r#"{{"part":{i}}}"#), vec![i as u8; 100])).collect();
    let meta = MessageMeta { expires_at: NOW + 60, media: Some(info.clone()), ..Default::default() };
    let sent = store.record_outgoing_media(&a_contact, NOW, "подпись", r#"{"head":1}"#, &parts, meta).unwrap();
    let q = store.outbox(a_contact.id).unwrap();
    assert_eq!(q.iter().map(|o| (o.part, o.parts)).collect::<Vec<_>>(), vec![(0, 4), (1, 4), (2, 4), (3, 4)]);
    assert_eq!(store.part_count(&info.id).unwrap(), 3);
    let got = store.parts(&info.id, 3).unwrap().unwrap();
    assert_eq!(got[2].as_slice(), &[2u8; 100]);
    assert_eq!(store.media_owner(&info.id).unwrap(), Some(MediaOwner::Message { contact: a_contact.id, seq: sent.seq, chunks: 3 }));
    let read = store.message(a_contact.id, sent.seq).unwrap().unwrap();
    assert_eq!(read.media.as_ref().unwrap(), &info);
    assert_eq!(read.text, "подпись");

    // Части уходят по одной; «отправлено» — только после последней.
    store.outbox_part_done(a_contact.id, sent.seq, 0, None).unwrap();
    store.outbox_part_done(a_contact.id, sent.seq, 1, None).unwrap();
    assert_eq!(store.outbox(a_contact.id).unwrap().len(), 2);
    assert_eq!(store.message(a_contact.id, sent.seq).unwrap().unwrap().state, Delivery::Sending);

    // Входящее: части могут прийти раньше сообщения.
    let other = MediaInfo { id: [8; 16], ..media(MEDIA_CHUNK + 1) };
    assert!(store.put_part(b_contact.id, &other.id, 1, b"second").unwrap());
    assert!(!store.put_part(b_contact.id, &other.id, 1, b"second").unwrap(), "повтор не ложится второй раз");
    assert_eq!(store.media_owner(&other.id).unwrap(), None);
    assert!(store.parts(&other.id, 2).unwrap().is_none(), "первой части ещё нет");

    // Срок вышел: сообщение, его части и остаток очереди стёрты, опоздавшие части не ложатся.
    let (gone, _) = store.expire(NOW + 60).unwrap();
    assert_eq!(gone, vec![(a_contact.id, sent.seq)]);
    assert_eq!(store.part_count(&info.id).unwrap(), 0);
    assert!(store.outbox(a_contact.id).unwrap().is_empty());
    assert_eq!(store.media_owner(&info.id).unwrap(), Some(MediaOwner::Gone));
    assert!(!store.put_part(a_contact.id, &info.id, 0, b"late").unwrap());

    // Удаление контакта забирает и части, пришедшие без сообщения.
    store.delete_contact(b_contact.id).unwrap();
    assert_eq!(store.part_count(&other.id).unwrap(), 0);
    drop(store);

    // В файле нет ни подписи, ни данных частей, ни миниатюры.
    let raw = std::fs::read(&db.0).unwrap();
    for secret in ["подпись".as_bytes(), b"thumb-jpeg", b"second", &[2u8; 100]] {
        assert!(!raw.windows(secret.len()).any(|w| w == secret));
    }
}

#[test]
fn delete_message_and_remote_delete() {
    let db = TempDb::new("delete");
    let (_, a_contact, _, b_contact) = pair();
    let mut store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    store.put_contact(&a_contact).unwrap();

    // Исходящий файл, который ещё уходит: часть 0 отправлена, части 1–3 в очереди.
    let info = media(MEDIA_CHUNK * 2 + 10);
    let parts: Vec<(String, Vec<u8>)> = (0..3).map(|i| (format!(r#"{{"part":{i}}}"#), vec![1; 10])).collect();
    let meta = MessageMeta { media: Some(info.clone()), event_id: Some([9; 32]), ..Default::default() };
    let sent = store.record_outgoing_media(&a_contact, NOW, "", r#"{"head":1}"#, &parts, meta).unwrap();
    assert_eq!(store.message(a_contact.id, sent.seq).unwrap().unwrap().event_id, Some([9; 32]));
    store.outbox_part_done(a_contact.id, sent.seq, 0, None).unwrap();
    let erased = store.delete_message(a_contact.id, sent.seq).unwrap().unwrap();
    assert!(!erased.never_sent && erased.parts_pending);
    assert!(store.message(a_contact.id, sent.seq).unwrap().is_none());
    assert!(store.outbox(a_contact.id).unwrap().is_empty());
    assert_eq!(store.media_owner(&info.id).unwrap(), Some(MediaOwner::Gone));
    assert!(store.delete_message(a_contact.id, sent.seq).unwrap().is_none());

    // Неотправленный текст: просто исчезает из очереди.
    let queued = store.record_outgoing(&a_contact, NOW, "черновик", r#"{"e":1}"#).unwrap();
    let erased = store.delete_message(a_contact.id, queued.seq).unwrap().unwrap();
    assert!(erased.never_sent && !erased.parts_pending);
    assert!(store.outbox(a_contact.id).unwrap().is_empty());

    // Служебная команда в очереди не трогает переписку и уходит без «доставки».
    store.queue_control(&a_contact, NOW, r#"{"control":1}"#).unwrap();
    let q = store.outbox(a_contact.id).unwrap();
    assert_eq!(q.len(), 1);
    assert!(q[0].seq < 0);
    store.outbox_part_done(a_contact.id, q[0].seq, 0, Some(Delivery::Sent)).unwrap();
    assert!(store.outbox(a_contact.id).unwrap().is_empty());

    // Входящее помнит своё событие; собеседник удаляет его у всех.
    let got = store.record_incoming(&b_contact, &[7; 32], NOW, "привет").unwrap();
    assert_eq!(got.event_id, Some([7; 32]));
    assert_eq!(store.apply_remote_delete(&b_contact, &[70; 32], &[7; 32], None).unwrap(), Some(got.seq));
    assert!(store.message(b_contact.id, got.seq).unwrap().is_none());
    assert!(store.is_seen(&[70; 32]).unwrap());

    // Своё исходящее чужой командой не стирается.
    let own = store.record_outgoing_with(&b_contact, NOW, "моё", r#"{"e":2}"#, MessageMeta { event_id: Some([8; 32]), ..Default::default() }).unwrap();
    assert_eq!(store.apply_remote_delete(&b_contact, &[71; 32], &[8; 32], None).unwrap(), None);
    assert!(store.message(b_contact.id, own.seq).unwrap().is_some());

    // Команда пришла раньше сообщения: оно будет пропущено, части файла не лягут.
    let late = MediaInfo { id: [4; 16], ..media(100) };
    assert_eq!(store.apply_remote_delete(&b_contact, &[72; 32], &[6; 32], Some(&late.id)).unwrap(), None);
    assert!(store.is_seen(&[6; 32]).unwrap());
    assert!(!store.put_part(b_contact.id, &late.id, 0, b"x").unwrap());
}

/// Группа: состав и ключи переживают перезапуск, повтор не ложится дважды,
/// чужую правку не принять, удаление стирает всё.
#[test]
fn group_roundtrip_dedupe_and_delete() {
    use opal_core::group::{open as open_group, GroupReceiver, GroupSecret, GroupSender};
    use opal_store::{Group, GroupInvite, Member};

    let db = TempDb::new("group");
    let mut store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    let mut alice = GroupSender::new();
    let me = GroupSender::new();
    let secret = GroupSecret::generate();
    let alice_id = [1u8; 32];
    let mut g = Group {
        id: ContactId::random(),
        name: "Дача".into(),
        admin: alice_id,
        via: Some(ContactId::random()),
        version: 3,
        secret: secret.clone(),
        previous: Some((GroupSecret::generate(), NOW + 100)),
        relays: vec!["wss://relay.example.org".into()],
        timer: 3600,
        nick: "Боб".into(),
        members: vec![
            Member { identity: alice_id, nick: "Алиса".into(), key: alice.session_key().to_vec(), receiver: GroupReceiver::from_key(&alice.session_key()).unwrap() },
            Member { identity: [2; 32], nick: "Боб".into(), key: me.session_key().to_vec(), receiver: GroupReceiver::from_key(&me.session_key()).unwrap() },
        ],
        sender: me,
        added_at: NOW,
        synced_until: NOW,
        left: false,
        invited: vec![(ContactId::random(), NOW)],
    };
    store.put_group(&g).unwrap();

    // Сообщение Алисы: расшифровываем ключом из записи, кладём; повтор — мимо.
    let packet = alice.encrypt(&secret, b"hello", NOW).unwrap();
    let sealed = open_group(&secret, &packet.body).unwrap();
    let (data, index) = g.member_by_session(&sealed.sender).unwrap().receiver.decrypt(&sealed).unwrap();
    assert_eq!((data.as_slice(), index), (&b"hello"[..], 0));
    let tag = [9u8; 32];
    let meta = MessageMeta { author: Some(alice_id), ..Default::default() };
    let first = store.record_group_incoming(&g, &[5; 32], &tag, NOW, "hello", meta.clone()).unwrap().unwrap();
    assert_eq!(first.author, Some(alice_id));
    assert!(store.record_group_incoming(&g, &[6; 32], &tag, NOW, "hello", meta).unwrap().is_none(), "переупакованный повтор");

    // Правка: от автора — да, от другого участника — нет.
    assert!(store.apply_group_edit(&g, &[7; 32], &[5; 32], &[2; 32], "подделка").unwrap().is_none());
    let edited = store.apply_group_edit(&g, &[8; 32], &[5; 32], &alice_id, "hello!").unwrap().unwrap();
    assert!(edited.edited && edited.text == "hello!");

    // Своё: храповик продвинулся и сохранился вместе с сообщением.
    let mine = g.sender.encrypt(&g.secret, b"hi", NOW).unwrap();
    let out = store.record_outgoing_in(opal_store::Chat::Group(&g), NOW, "hi", "{}", MessageMeta::default()).unwrap();
    assert_eq!(store.outbox(g.id).unwrap().len(), 1);
    store.put_group_invite(&GroupInvite { group: ContactId::random(), name: "Работа".into(), from: ContactId::random(), at: NOW }).unwrap();
    drop(store);

    let mut store = Store::open(&db.0, &DEVICE, None).unwrap();
    let mut back = store.group(g.id).unwrap().unwrap();
    assert_eq!((back.name.as_str(), back.version, back.timer, back.nick.as_str()), ("Дача", 3, 3600, "Боб"));
    assert_eq!(back.secret.as_bytes(), secret.as_bytes());
    assert!(back.previous.is_some() && back.via == g.via && back.invited.len() == 1);
    assert_eq!(back.members.len(), 2);
    assert_eq!(back.member(&alice_id).unwrap().nick, "Алиса");
    // Своё сообщение читается своим же ключом из сохранённой записи участника.
    let s = open_group(&back.secret, &mine.body).unwrap();
    assert_eq!(back.member_by_session(&s.sender).unwrap().identity, [2; 32]);
    // Сохранённый храповик продолжает с того же места: номер 1.
    let next = back.sender.encrypt(&back.secret, b"again", NOW).unwrap();
    let s = open_group(&back.secret, &next.body).unwrap();
    assert_eq!(back.member_by_session(&s.sender).unwrap().receiver.decrypt(&s).unwrap().1, 1);
    let msgs = store.messages(g.id, None, 10).unwrap();
    assert_eq!(msgs.len(), 2);
    assert!(msgs.iter().any(|m| m.seq == out.seq && m.outgoing && m.author.is_none()));
    assert_eq!(store.groups().unwrap().len(), 1);
    assert_eq!(store.group_invites().unwrap()[0].name, "Работа");

    let invite = store.group_invites().unwrap()[0].group;
    store.delete_group_invite(invite).unwrap();
    assert!(store.group_invites().unwrap().is_empty());
    store.delete_group(g.id).unwrap();
    assert!(store.group(g.id).unwrap().is_none());
    assert!(store.messages(g.id, None, 10).unwrap().is_empty());
    assert!(store.outbox(g.id).unwrap().is_empty());
}

#[test]
fn devices_contact_v4_own_devices_and_stubs() {
    let db = TempDb::new("devices");
    let store = Store::create(&db.0, &DEVICE, None, FAST).unwrap();
    let (_alice, mut contact, bob, _) = pair();
    let peer = contact.peer;
    // A second device of the contact, session over its fallback key.
    let mut laptop = Identity::generate();
    let fb = laptop.new_fallback_key().unwrap();
    let secret = *contact.conversation.address_secret();
    let conv = bob.session_to_device(laptop.identity_key(), fb, secret, contact.conversation.role()).unwrap();
    contact.devices.push(opal_store::PeerDevice { identity: laptop.identity_key(), conversation: conv });
    contact.multi = true;
    contact.previous = Some(([8; 32], NOW + 60));
    store.put_contact(&contact).unwrap();
    let back = store.contact(contact.id).unwrap().unwrap();
    assert_eq!(back.peer, peer);
    assert!(back.multi);
    assert_eq!(back.devices.len(), 1);
    assert_eq!(back.devices[0].identity, laptop.identity_key());
    assert_eq!(back.previous, Some(([8; 32], NOW + 60)));

    assert!(store.own_devices().unwrap().is_none());
    let own = opal_store::OwnDevices {
        person: [1; 32],
        main: true,
        secret: [2; 32],
        fallback: fb,
        relays: vec!["wss://relay.example.org".into()],
        synced_until: NOW,
        devices: vec![opal_store::OwnDevice {
            identity: laptop.identity_key(),
            name: "Laptop".into(),
            added_at: NOW,
            fallback: fb,
            conversation: back.devices.into_iter().next().unwrap().conversation,
        }],
        removed: false,
    };
    store.put_own_devices(&own).unwrap();
    let o = store.own_devices().unwrap().unwrap();
    assert!(o.main && !o.removed);
    assert_eq!((o.person, o.secret, o.devices.len()), ([1; 32], [2; 32], 1));
    assert_eq!((o.devices[0].name.as_str(), o.devices[0].fallback), ("Laptop", fb));

    let stub = opal_store::ContactStub {
        id: ContactId::random(),
        name: "Carol".into(),
        relays: vec!["wss://relay.example.org".into()],
        peer_relays: vec!["wss://relay.example.org".into()],
        added_at: NOW,
        timer: 3600,
        secret: [3; 32],
        role: opal_core::Role::Invitee,
        peer: [4; 32],
    };
    store.put_contact_stub(&stub).unwrap();
    let stubs = store.contact_stubs().unwrap();
    assert_eq!((stubs.len(), stubs[0].role, stubs[0].timer), (1, opal_core::Role::Invitee, 3600));
    store.delete_contact_stub(stub.id).unwrap();
    assert!(store.contact_stubs().unwrap().is_empty());
    store.delete_own_devices().unwrap();
    assert!(store.own_devices().unwrap().is_none());
}
