//! Движок целиком: два клиента на тестовом релее (без Tor и без внешней сети).
//! Знакомство, переписка, перезапуск, очередь при недоступном релее.

#[path = "../../transport/tests/support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::time::Duration;

use opal_engine::{ContactId, Delivery, Engine, EngineConfig, EngineEvent, NetworkMode};
use opal_store::{KdfParams, Store};
use tokio::sync::broadcast::Receiver;
use tokio::time::timeout;

const DEVICE: [u8; 32] = [21; 32];

struct TempDb(PathBuf);

impl TempDb {
    fn new(name: &str) -> Self {
        // Часы Windows грубые: параллельные тесты получили бы одно имя. Счётчик + номер процесса.
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        Self(std::env::temp_dir().join(format!("opal-engine-{name}-{}-{n}-{t}.db", std::process::id())))
    }
    fn create(&self) -> Store {
        Store::create(&self.0, &DEVICE, None, KdfParams::INSECURE_FAST).unwrap()
    }
    fn open(&self) -> Store {
        Store::open(&self.0, &DEVICE, None).unwrap()
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        for suffix in ["", "-journal"] {
            let mut p = self.0.clone().into_os_string();
            p.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(p));
        }
    }
}

/// Быстрые таймеры и все соединения — на тестовый релей.
fn config(relay_url: &str) -> EngineConfig {
    let mut c = EngineConfig::new(NetworkMode::DirectWithConsent);
    // В приглашение ядро пускает только wss://, а тестовый релей — ws://127.0.0.1.
    c.relays = vec!["wss://relay.invalid".into()];
    c.connect_override = Some(relay_url.to_string());
    c.reconnect_min = Duration::from_millis(100);
    c.reconnect_max = Duration::from_millis(400);
    c.tick = Duration::from_millis(200);
    // Пустышки и задержка ответов только мешали бы считать события; их проверяет свой тест.
    c.cover_every = None;
    c.reply_delay = Duration::ZERO;
    c.new_chat_timer = 0;
    c
}

/// Остановить движки до удаления файлов (на Windows открытый файл не удалить).
async fn finish(engines: Vec<Engine>) {
    for e in engines {
        drop(e.shutdown().await.unwrap());
    }
}

/// Ждёт событие, подходящее под условие.
async fn expect<T>(rx: &mut Receiver<EngineEvent>, what: &str, mut pick: impl FnMut(&EngineEvent) -> Option<T>) -> T {
    timeout(Duration::from_secs(10), async {
        loop {
            match rx.recv().await {
                Ok(e) => {
                    if let Some(v) = pick(&e) {
                        return v;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(e) => panic!("события кончились: {e}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("не дождались: {what}"))
}

async fn incoming(rx: &mut Receiver<EngineEvent>, text: &str) {
    expect(rx, text, |e| match e {
        EngineEvent::Message(m) if !m.outgoing && m.text == text => Some(()),
        _ => None,
    })
    .await
}

async fn delivered(rx: &mut Receiver<EngineEvent>, seq: i64) {
    expect(rx, "доставка", |e| match e {
        EngineEvent::Delivery { seq: s, state: Delivery::Sent, .. } if *s == seq => Some(()),
        _ => None,
    })
    .await
}

/// Алиса приглашает, Боб принимает. Возвращает (контакт Боба у Алисы, контакт Алисы у Боба).
async fn introduce(alice: &Engine, a_rx: &mut Receiver<EngineEvent>, bob: &Engine, b_rx: &mut Receiver<EngineEvent>) -> (ContactId, ContactId) {
    let invite = alice.create_invite("Боб").unwrap();
    assert!(invite.link.starts_with("opal://invite#opal1"));
    let a_of_b = bob.accept_invite(&invite.link, "Алиса", "Привет, это Боб!").unwrap();
    let b_of_a = expect(a_rx, "контакт у Алисы", |e| match e {
        EngineEvent::ContactAdded { contact } => Some(*contact),
        _ => None,
    })
    .await;
    assert_eq!(b_of_a, invite.id, "контакт появляется под идентификатором приглашения");
    incoming(a_rx, "Привет, это Боб!").await;
    expect(b_rx, "первое сообщение доставлено", |e| matches!(e, EngineEvent::Delivery { state: Delivery::Sent, .. }).then_some(())).await;
    (b_of_a, a_of_b)
}

#[tokio::test]
async fn invite_chat_and_safety_codes() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("a"), TempDb::new("b"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());

    let (bob_id, alice_id) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    for i in 0..3 {
        let m = alice.send(bob_id, &format!("Алиса {i}")).await.unwrap();
        assert_eq!(m.state, Delivery::Sending);
        delivered(&mut a_rx, m.seq).await;
        incoming(&mut b_rx, &format!("Алиса {i}")).await;
        let m = bob.send(alice_id, &format!("Боб {i}")).await.unwrap();
        delivered(&mut b_rx, m.seq).await;
        incoming(&mut a_rx, &format!("Боб {i}")).await;
    }

    let history = alice.messages(bob_id, None, 100).unwrap();
    assert_eq!(history.len(), 7);
    assert_eq!(history[0].text, "Привет, это Боб!");
    assert!(history.iter().filter(|m| m.outgoing).all(|m| m.state == Delivery::Sent));

    let a_code = &alice.contacts().unwrap()[0].safety_code;
    let b_code = &bob.contacts().unwrap()[0].safety_code;
    assert_eq!(a_code, b_code, "коды безопасности совпадают у обоих");

    assert!(matches!(alice.send(bob_id, "   ").await, Err(opal_engine::EngineError::Empty)));
    assert!(matches!(alice.send(ContactId::random(), "кому?").await, Err(opal_engine::EngineError::UnknownContact)));
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn messages_wait_for_restart() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("a"), TempDb::new("b"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (bob_id, alice_id) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    // Алиса закрыла приложение; Боб пишет.
    drop(alice.shutdown().await.unwrap());
    let m = bob.send(alice_id, "пока тебя не было").await.unwrap();
    delivered(&mut b_rx, m.seq).await;

    // Алиса открыла снова: контакт на месте, пропущенное догружается с релея.
    let alice = Engine::start(da.open(), config(&relay.url)).await.unwrap();
    let mut a_rx = alice.subscribe();
    incoming(&mut a_rx, "пока тебя не было").await;
    assert_eq!(alice.contacts().unwrap()[0].id, bob_id);

    // И сессия после перезапуска продолжает работать в обе стороны.
    let m = alice.send(bob_id, "я вернулась").await.unwrap();
    delivered(&mut a_rx, m.seq).await;
    incoming(&mut b_rx, "я вернулась").await;

    // Ничего не пришло дважды.
    let texts: Vec<_> = alice.messages(bob_id, None, 100).unwrap().into_iter().map(|m| m.text).collect();
    assert_eq!(texts, vec!["Привет, это Боб!", "пока тебя не было", "я вернулась"]);
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn invite_survives_restart() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("a"), TempDb::new("b"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let invite = alice.create_invite("Боб").unwrap();
    drop(alice.shutdown().await.unwrap());

    let alice = Engine::start(da.open(), config(&relay.url)).await.unwrap();
    assert_eq!(alice.pending_invites().unwrap().len(), 1);
    let mut a_rx = alice.subscribe();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    bob.accept_invite(&invite.link, "Алиса", "ответ после перезапуска").unwrap();
    incoming(&mut a_rx, "ответ после перезапуска").await;
    assert!(alice.pending_invites().unwrap().is_empty());
    assert_eq!(alice.contacts().unwrap()[0].name, "Боб");
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn queue_waits_for_relay_to_come_up() {
    // Релея ещё нет: порт занят и сразу освобождён, туда никто не отвечает.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let url = format!("ws://127.0.0.1:{port}");
    let (da, db) = (TempDb::new("a"), TempDb::new("b"));
    let alice = Engine::start(da.create(), config(&url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());

    let invite = alice.create_invite("Боб").unwrap();
    let alice_id = bob.accept_invite(&invite.link, "Алиса", "отправлено без связи").unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(bob.messages(alice_id, None, 10).unwrap()[0].state, Delivery::Sending);

    // Релей появился — оба переподключаются, очередь уходит, приглашение срабатывает.
    let _relay = support::start_at(port).await;
    incoming(&mut a_rx, "отправлено без связи").await;
    expect(&mut b_rx, "доставка после появления связи", |e| matches!(e, EngineEvent::Delivery { state: Delivery::Sent, .. }).then_some(())).await;
    assert_eq!(bob.messages(alice_id, None, 10).unwrap()[0].state, Delivery::Sent);
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn rename_and_delete() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("a"), TempDb::new("b"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (bob_id, _) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    alice.rename(bob_id, "Боб (сосед)").await.unwrap();
    assert_eq!(alice.contacts().unwrap()[0].name, "Боб (сосед)");
    // Переименование не трогает сессию: писать можно дальше.
    let m = alice.send(bob_id, "после переименования").await.unwrap();
    delivered(&mut a_rx, m.seq).await;
    incoming(&mut b_rx, "после переименования").await;

    alice.delete(bob_id).await.unwrap();
    assert!(alice.contacts().unwrap().is_empty());
    assert!(alice.messages(bob_id, None, 10).unwrap().is_empty());
    assert!(matches!(alice.send(bob_id, "нет контакта").await, Err(opal_engine::EngineError::UnknownContact)));
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn same_invite_accepted_twice_keeps_one_contact() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("a"), TempDb::new("b"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();

    let invite = alice.create_invite("Боб").unwrap();
    let first = bob.accept_invite(&invite.link, "Алиса", "первый ответ").unwrap();
    match bob.accept_invite(&invite.link, "А", "второй раз") {
        Err(opal_engine::EngineError::InviteUsed(id)) => assert_eq!(id, first),
        other => panic!("ждали InviteUsed, а пришло {other:?}"),
    }
    assert_eq!(bob.contacts().unwrap().len(), 1);

    // Контакт удалили — то же приглашение снова можно принять.
    bob.delete(first).await.unwrap();
    assert!(bob.accept_invite(&invite.link, "Алиса", "снова").is_ok());
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn disappearing_timer_is_shared_and_messages_carry_expiry() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("ta"), TempDb::new("tb"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (bob_id, alice_id) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    assert!(alice.set_timer(bob_id, 123).await.is_err(), "только таймеры из списка");
    let notice = alice.set_timer(bob_id, 3600).await.unwrap();
    assert_eq!(notice.timer, Some(3600));
    assert!(notice.text.is_empty());
    let got = expect(&mut b_rx, "отметка о таймере у Боба", |e| match e {
        EngineEvent::Message(m) if !m.outgoing && m.timer.is_some() => Some(m.clone()),
        _ => None,
    })
    .await;
    assert_eq!(got.timer, Some(3600));
    assert_eq!(bob.contacts().unwrap()[0].timer, 3600, "таймер стал общим");
    assert_eq!(alice.contacts().unwrap()[0].timer, 3600);

    let sent = alice.send(bob_id, "исчезну через час").await.unwrap();
    assert!(sent.expires_at >= sent.at + 3600 && sent.expires_at <= sent.at + 3601);
    let recv = expect(&mut b_rx, "исчезающее у Боба", |e| match e {
        EngineEvent::Message(m) if !m.outgoing && m.text == "исчезну через час" => Some(m.clone()),
        _ => None,
    })
    .await;
    assert!(recv.expires_at >= recv.at + 3600, "срок пришёл вместе с текстом");

    // Боб выключает — у Алисы тоже выключается, новые сообщения бессрочные.
    bob.set_timer(alice_id, 0).await.unwrap();
    expect(&mut a_rx, "выключение у Алисы", |e| match e {
        EngineEvent::Message(m) if !m.outgoing && m.timer == Some(0) => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(alice.contacts().unwrap()[0].timer, 0);
    let plain = alice.send(bob_id, "навсегда").await.unwrap();
    assert_eq!(plain.expires_at, 0);
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn photo_travels_in_parts_and_arrives_whole() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("ma"), TempDb::new("mb"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (bob_id, alice_id) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    // Девять частей: больше, чем уходит за один заход.
    let size = opal_store::MEDIA_CHUNK as usize * 8 + 1234;
    let data: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
    let draft = |data: Vec<u8>| opal_engine::MediaDraft {
        kind: opal_engine::MediaKind::Photo,
        data,
        width: 1600,
        height: 1200,
        duration_ms: 0,
        thumb: b"tiny-jpeg".to_vec(),
        caption: "закат".into(),
        name: String::new(),
    };
    assert!(alice.send_media(bob_id, draft(vec![0; opal_engine::MAX_MEDIA + 1])).await.is_err());
    let sent = alice.send_media(bob_id, draft(data.clone())).await.unwrap();
    assert_eq!(sent.media.as_ref().unwrap().chunks(), 9);
    assert_eq!(alice.media(bob_id, sent.seq).unwrap().unwrap().as_slice(), &data[..], "у отправителя файл тоже есть");

    let got = expect(&mut b_rx, "описание фото у Боба", |e| match e {
        EngineEvent::Message(m) if m.media.is_some() => Some(m.clone()),
        _ => None,
    })
    .await;
    assert_eq!(got.text, "закат");
    assert_eq!(got.media.as_ref().unwrap().thumb, b"tiny-jpeg");
    expect(&mut b_rx, "все части у Боба", |e| match e {
        EngineEvent::Progress { seq, done, total, .. } if *seq == got.seq && done == total => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(bob.media(alice_id, got.seq).unwrap().unwrap().as_slice(), &data[..]);
    assert_eq!(bob.media_have(&got), 9);
    expect(&mut a_rx, "фото отправлено", |e| match e {
        EngineEvent::Delivery { seq, state: Delivery::Sent, .. } if *seq == sent.seq => Some(()),
        _ => None,
    })
    .await;

    // Чат после файла живой.
    alice.send(bob_id, "дошло?").await.unwrap();
    expect(&mut b_rx, "текст после фото", |e| match e {
        EngineEvent::Message(m) if m.text == "дошло?" => Some(()),
        _ => None,
    })
    .await;
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn delete_for_me_and_for_everyone() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("da"), TempDb::new("db"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (bob_id, alice_id) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;
    let texts = |e: &Engine, c: ContactId| e.messages(c, None, 50).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>();

    let keep = alice.send(bob_id, "останусь у Боба").await.unwrap();
    incoming(&mut b_rx, "останусь у Боба").await;
    let gone = alice.send(bob_id, "сотри меня").await.unwrap();
    incoming(&mut b_rx, "сотри меня").await;
    delivered(&mut a_rx, gone.seq).await;

    // «У меня»: у Алисы пропало, у Боба осталось.
    alice.delete_message(bob_id, keep.seq, false).await.unwrap();
    assert!(!texts(&alice, bob_id).contains(&"останусь у Боба".to_string()));

    // «У всех»: пропадает и у Боба.
    alice.delete_message(bob_id, gone.seq, true).await.unwrap();
    let bob_seq = bob.messages(alice_id, None, 50).unwrap().into_iter().find(|m| m.text == "сотри меня").unwrap().seq;
    expect(&mut b_rx, "удаление у Боба", |e| match e {
        EngineEvent::Deleted { seq, .. } if *seq == bob_seq => Some(()),
        _ => None,
    })
    .await;
    let left = texts(&bob, alice_id);
    assert!(left.contains(&"останусь у Боба".to_string()));
    assert!(!left.contains(&"сотри меня".to_string()));

    // Боб не может стереть у Алисы её сообщение: чужое удаляется только у себя.
    let mine = bob.send(alice_id, "моё").await.unwrap();
    incoming(&mut a_rx, "моё").await;
    let alices = alice.messages(bob_id, None, 50).unwrap().into_iter().find(|m| m.text == "моё").unwrap();
    alice.delete_message(bob_id, alices.seq, true).await.unwrap();
    assert!(texts(&bob, alice_id).contains(&"моё".to_string()), "у автора осталось");
    let _ = mine;

    // Чат после удалений живой.
    alice.send(bob_id, "дальше").await.unwrap();
    incoming(&mut b_rx, "дальше").await;
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn lost_part_is_asked_again() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("ra"), TempDb::new("rb"));
    // У Алисы «теряется» часть №1 (релей её якобы принял), Боб ждёт полсекунды и просит заново.
    let mut ca = config(&relay.url);
    ca.lose_parts = vec![1];
    let mut cb = config(&relay.url);
    cb.repair_after = Duration::from_millis(500);
    let alice = Engine::start(da.create(), ca).await.unwrap();
    let bob = Engine::start(db.create(), cb).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (bob_id, alice_id) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    let size = opal_store::MEDIA_CHUNK as usize * 3 + 77;
    let data: Vec<u8> = (0..size).map(|i| (i * 7 % 253) as u8).collect();
    let draft = opal_engine::MediaDraft {
        kind: opal_engine::MediaKind::Photo,
        data: data.clone(),
        width: 10,
        height: 10,
        duration_ms: 0,
        thumb: Vec::new(),
        caption: String::new(),
        name: String::new(),
    };
    let sent = alice.send_media(bob_id, draft).await.unwrap();
    delivered(&mut a_rx, sent.seq).await;
    let got = expect(&mut b_rx, "описание у Боба", |e| match e {
        EngineEvent::Message(m) if m.media.is_some() => Some(m.clone()),
        _ => None,
    })
    .await;
    expect(&mut b_rx, "потерянная часть дошла по просьбе", |e| match e {
        EngineEvent::Progress { seq, done, total, .. } if *seq == got.seq && done == total => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(bob.media(alice_id, got.seq).unwrap().unwrap().as_slice(), &data[..]);
    finish(vec![alice, bob]).await;
}

#[tokio::test]
async fn contacts_move_to_new_network_without_losing_files() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("na"), TempDb::new("nb"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (bob_id, alice_id) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    // Файл в пути, и тут сеть меняется (как при переходе на свежий WebTunnel).
    let size = opal_store::MEDIA_CHUNK as usize * 5 + 11;
    let data: Vec<u8> = (0..size).map(|i| (i * 13 % 251) as u8).collect();
    let draft = opal_engine::MediaDraft {
        kind: opal_engine::MediaKind::Photo,
        data: data.clone(),
        width: 10,
        height: 10,
        duration_ms: 0,
        thumb: Vec::new(),
        caption: String::new(),
        name: String::new(),
    };
    let sent = alice.send_media(bob_id, draft).await.unwrap();
    alice.renew_network();
    bob.renew_network();
    delivered(&mut a_rx, sent.seq).await;
    let got = expect(&mut b_rx, "описание у Боба", |e| match e {
        EngineEvent::Message(m) if m.media.is_some() => Some(m.clone()),
        _ => None,
    })
    .await;
    expect(&mut b_rx, "файл целиком", |e| match e {
        EngineEvent::Progress { seq, done, total, .. } if *seq == got.seq && done == total => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(bob.media(alice_id, got.seq).unwrap().unwrap().as_slice(), &data[..]);

    // После переезда переписка идёт в обе стороны.
    alice.send(bob_id, "через новую сеть").await.unwrap();
    incoming(&mut b_rx, "через новую сеть").await;
    bob.send(alice_id, "и обратно").await.unwrap();
    incoming(&mut a_rx, "и обратно").await;
    finish(vec![alice, bob]).await;
}

/// Один релей пары не отвечает: оба клиента сами добавляют запасной, сообщают
/// друг другу, где теперь читают, бросают мёртвый — и переписка идёт дальше.
#[tokio::test]
async fn pair_moves_to_spare_relay_when_one_dies() {
    let good = support::start().await;
    let spare = support::start().await;
    // «Мёртвый» релей: принимает TCP и сразу рвёт — рукопожатие WebSocket не выходит.
    // (Закрытый порт не годится: в Windows отказ в соединении ждёт пару секунд.)
    let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = dead.accept().await {
            drop(socket);
        }
    });
    let cfg = || {
        let mut c = EngineConfig::new(NetworkMode::DirectWithConsent);
        c.relays = vec!["wss://good.invalid".into(), "wss://dead.invalid".into()];
        c.spare_relays = vec!["wss://spare.invalid".into()];
        c.relay_map = vec![
            ("wss://good.invalid".into(), good.url.clone()),
            ("wss://dead.invalid".into(), format!("ws://127.0.0.1:{dead_port}")),
            ("wss://spare.invalid".into(), spare.url.clone()),
        ];
        c.reconnect_min = Duration::from_millis(100);
        c.reconnect_max = Duration::from_millis(400);
        c.relay_retry = Duration::from_millis(150);
        c.tick = Duration::from_millis(200);
        c.mend_every = Duration::from_millis(300);
        c.relay_dead_after = Duration::ZERO;
        c.cover_every = None;
        c.new_chat_timer = 0;
        c
    };
    let (da, db) = (TempDb::new("a"), TempDb::new("b"));
    let alice = Engine::start(da.create(), cfg()).await.unwrap();
    let bob = Engine::start(db.create(), cfg()).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (b_of_a, a_of_b) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    // Пары чинятся сами: мёртвый релей набирает отказы, его место занимает запасной.
    let on_spare = |e: &EngineEvent| match e {
        EngineEvent::Relay { relay, connected: true, .. } if *relay == spare.url => Some(()),
        _ => None,
    };
    expect(&mut a_rx, "Алиса на запасном", on_spare).await;
    expect(&mut b_rx, "Боб на запасном", on_spare).await;
    // Списки «читаю здесь» успевают дойти друг до друга.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let before = spare.store.lock().unwrap().len();
    let msg = bob.send(a_of_b, "через запасной").await.unwrap();
    incoming(&mut a_rx, "через запасной").await;
    delivered(&mut b_rx, msg.seq).await;
    let wrote_spare = spare.store.lock().unwrap().len() > before;
    finish(vec![alice, bob]).await;

    let expected = vec!["wss://good.invalid".to_string(), "wss://spare.invalid".to_string()];
    let at_alice = da.open().contact(b_of_a).unwrap().unwrap();
    let at_bob = db.open().contact(a_of_b).unwrap().unwrap();
    assert!(wrote_spare, "Боб пишет и на запасной релей, где теперь читает Алиса");
    assert_eq!(at_alice.relays, expected, "Алиса читает на живом и запасном");
    assert_eq!(at_bob.relays, expected, "Боб тоже");
    assert_eq!(at_alice.peer_relays, expected, "Алиса знает, где читает Боб");
    assert_eq!(at_bob.peer_relays, expected, "Боб знает, где читает Алиса");
}

/// Пустышки уходят сами, в переписке их не видно, а сессия после них не сбивается.
#[tokio::test]
async fn cover_traffic_is_invisible_to_both_sides() {
    let relay = support::start().await;
    let cfg = || {
        let mut c = config(&relay.url);
        c.cover_every = Some(Duration::from_millis(300));
        c
    };
    let (da, db) = (TempDb::new("a"), TempDb::new("b"));
    let alice = Engine::start(da.create(), cfg()).await.unwrap();
    let bob = Engine::start(db.create(), cfg()).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (b_of_a, a_of_b) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;
    let history = |e: &Engine, id| e.messages(id, None, 100).unwrap().len();
    let (a_before, b_before) = (history(&alice, b_of_a), history(&bob, a_of_b));

    let start = relay.store.lock().unwrap().len();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let covers = relay.store.lock().unwrap().len() - start;
    assert!(covers >= 4, "пустышек ушло {covers}");

    // Ни одного нового сообщения в переписке ни у кого.
    assert_eq!(history(&alice, b_of_a), a_before);
    assert_eq!(history(&bob, a_of_b), b_before);
    while let Ok(e) = a_rx.try_recv() {
        assert!(!matches!(e, EngineEvent::Message(_)), "Алисе показали пустышку");
    }
    while let Ok(e) = b_rx.try_recv() {
        assert!(!matches!(e, EngineEvent::Message(_)), "Бобу показали пустышку");
    }

    // После десятка пустышек в обе стороны настоящие сообщения идут как обычно.
    let m = alice.send(b_of_a, "после пустышек").await.unwrap();
    incoming(&mut b_rx, "после пустышек").await;
    delivered(&mut a_rx, m.seq).await;
    let m = bob.send(a_of_b, "и обратно").await.unwrap();
    incoming(&mut a_rx, "и обратно").await;
    delivered(&mut b_rx, m.seq).await;
    finish(vec![alice, bob]).await;
}

/// Новый чат сразу с исчезающими (ставит пригласивший, таймер общий), а
/// непрочитанное переживает перезапуск, пока переписку не открыли.
#[tokio::test]
async fn new_chat_timer_and_unread_survive_restart() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("ta"), TempDb::new("tb"));
    let week = 7 * 24 * 60 * 60;
    let mut ca = config(&relay.url);
    ca.new_chat_timer = week;
    let alice = Engine::start(da.create(), ca).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    assert_eq!(alice.new_chat_timer(), week);
    assert!(alice.cover_traffic(), "маскировка включена по умолчанию");
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (b_of_a, a_of_b) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    // Боб получает отметку о таймере, и таймер у пары общий.
    expect(&mut b_rx, "таймер у Боба", |e| match e {
        EngineEvent::Message(m) if m.timer == Some(week) && !m.outgoing => Some(()),
        _ => None,
    })
    .await;
    let timer = |e: &Engine, id| e.contacts().unwrap().into_iter().find(|c| c.id == id).unwrap().timer;
    assert_eq!(timer(&alice, b_of_a), week);
    assert_eq!(timer(&bob, a_of_b), week);

    // У Алисы: первое сообщение Боба и ещё два — непрочитанные (отметка таймера не считается).
    for text in ["раз", "два"] {
        bob.send(a_of_b, text).await.unwrap();
        incoming(&mut a_rx, text).await;
    }
    let unread = |e: &Engine, id| e.contacts().unwrap().into_iter().find(|c| c.id == id).unwrap().unread;
    assert_eq!(unread(&alice, b_of_a), 3);
    assert_eq!(unread(&bob, a_of_b), 0, "свои сообщения и отметки — не непрочитанное");
    finish(vec![alice, bob]).await;

    let alice = Engine::start(da.open(), config(&relay.url)).await.unwrap();
    assert_eq!(unread(&alice, b_of_a), 3, "после перезапуска счётчик тот же");
    alice.mark_read(b_of_a).unwrap();
    assert_eq!(unread(&alice, b_of_a), 0);
    alice.set_new_chat_timer(0).unwrap();
    assert_eq!(alice.new_chat_timer(), 0, "выбор пользователя главнее настройки движка");
    alice.set_cover_traffic(false).unwrap();
    finish(vec![alice]).await;

    let alice = Engine::start(da.open(), config(&relay.url)).await.unwrap();
    assert_eq!(unread(&alice, b_of_a), 0);
    assert!(!alice.cover_traffic(), "выключенная маскировка помнится");
    assert!(alice.set_new_chat_timer(42).is_err());
    finish(vec![alice]).await;
}

/// Мосты от контактов: подключённый через WebTunnel делится публичными мостами
/// этого вида (от Tor Project), но не своими — свои бывают частными.
#[tokio::test]
async fn contacts_share_working_public_bridges() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("fa"), TempDb::new("fb"));
    let public = "webtunnel 192.0.2.9:443 0123456789ABCDEF0123456789ABCDEF01234567 url=https://a.example/x";
    let private = "webtunnel 192.0.2.10:443 89ABCDEF0123456789ABCDEF0123456789ABCDEF url=https://b.example/y";
    let obfs4 = "obfs4 192.0.2.1:443 0123456789ABCDEF0123456789ABCDEF01234567 cert=AAAA iat-mode=0";
    let store = da.create();
    store.set_setting("auto_bridges", format!("{public}\n{obfs4}").as_bytes()).unwrap();
    store.set_setting("custom_bridges", private.as_bytes()).unwrap();
    let mut ca = config(&relay.url);
    ca.pretend_route = Some(opal_transport::Route::Bridge(opal_transport::BridgeKind::WebTunnel));
    ca.mend_every = Duration::from_millis(200);
    let alice = Engine::start(store, ca).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (b_of_a, a_of_b) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    // Мосты приходят служебным сообщением: в переписке их нет.
    timeout(Duration::from_secs(10), async {
        while bob.friend_bridges() == 0 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("мосты не дошли");
    assert_eq!(bob.friend_bridges(), 1, "только WebTunnel от Tor Project, без своего и без obfs4");
    assert!(bob.messages(a_of_b, None, 100).unwrap().iter().all(|m| !m.text.contains("webtunnel")));
    // Повторно не шлёт: раз в несколько дней.
    // Подтверждение на сообщение с мостами может ещё идти: ждём, пока счёт перестанет расти.
    let mut sent = relay.store.lock().unwrap().len();
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let n = relay.store.lock().unwrap().len();
        if n == sent {
            break;
        }
        sent = n;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(relay.store.lock().unwrap().len(), sent);

    // Выключил обмен — полученные забыты.
    bob.set_share_bridges(false).unwrap();
    assert_eq!(bob.friend_bridges(), 0);
    let _ = b_of_a;
    finish(vec![alice, bob]).await;
    let friend = db.open().setting("friend_bridges").unwrap().map(|v| v.to_vec()).unwrap_or_default();
    assert!(friend.is_empty());
}

/// Удобство переписки: ответ с цитатой, правка своего, файл с именем, поиск, «без звука».
#[tokio::test]
async fn reply_edit_file_search_and_mute() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("ca"), TempDb::new("cb"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (b_of_a, a_of_b) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    // Ответ: Алиса отвечает на первое сообщение Боба.
    let first = alice.messages(b_of_a, None, 10).unwrap().into_iter().find(|m| !m.outgoing).unwrap();
    let answer = alice.send_reply(b_of_a, "и тебе привет", Some(first.seq)).await.unwrap();
    let r = answer.reply.clone().unwrap();
    assert!(!r.mine && r.quote == "Привет, это Боб!", "у Алисы цитата чужого сообщения");
    let got = expect(&mut b_rx, "ответ у Боба", |e| match e {
        EngineEvent::Message(m) if m.text == "и тебе привет" => Some(m.clone()),
        _ => None,
    })
    .await;
    let r = got.reply.unwrap();
    assert!(r.mine, "у Боба цитата — его собственное сообщение");
    assert_eq!(r.quote, "Привет, это Боб!");

    // Правка: Алиса исправляет опечатку, у Боба текст меняется с отметкой.
    let typo = alice.send(b_of_a, "встречаемя в 7").await.unwrap();
    incoming(&mut b_rx, "встречаемя в 7").await;
    let fixed = alice.edit(b_of_a, typo.seq, "встречаемся в 7").await.unwrap();
    assert!(fixed.edited);
    let edited = expect(&mut b_rx, "правка у Боба", |e| match e {
        EngineEvent::Edited(m) => Some(m.clone()),
        _ => None,
    })
    .await;
    assert_eq!((edited.text.as_str(), edited.edited), ("встречаемся в 7", true));
    let at_bob = bob.messages(a_of_b, None, 50).unwrap();
    assert!(at_bob.iter().any(|m| m.text == "встречаемся в 7" && m.edited));
    assert!(!at_bob.iter().any(|m| m.text == "встречаемя в 7"));
    // Чужое не правится.
    let theirs = alice.messages(b_of_a, None, 50).unwrap().into_iter().find(|m| !m.outgoing).unwrap();
    assert!(alice.edit(b_of_a, theirs.seq, "подделка").await.is_err());

    // Файл: имя с путём превращается в безопасное, сам файл доходит целиком.
    let data: Vec<u8> = (0..(opal_store::MEDIA_CHUNK as usize * 2 + 5)).map(|i| (i % 251) as u8).collect();
    let draft = opal_engine::MediaDraft {
        kind: opal_engine::MediaKind::File,
        data: data.clone(),
        width: 0,
        height: 0,
        duration_ms: 0,
        thumb: Vec::new(),
        caption: "договор".into(),
        name: "C:\\Users\\alice\\Документы\\Договор аренды.pdf".into(),
    };
    let sent = alice.send_media(b_of_a, draft).await.unwrap();
    assert_eq!(sent.media.as_ref().unwrap().name, "Договор аренды.pdf");
    delivered(&mut a_rx, sent.seq).await;
    let file = expect(&mut b_rx, "файл у Боба", |e| match e {
        EngineEvent::Message(m) if m.media.as_ref().is_some_and(|x| x.kind == opal_engine::MediaKind::File) => Some(m.clone()),
        _ => None,
    })
    .await;
    assert_eq!(file.media.as_ref().unwrap().name, "Договор аренды.pdf");
    assert_eq!(file.text, "договор");
    timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(Some(bytes)) = bob.media(a_of_b, file.seq) {
                assert_eq!(&bytes[..], &data[..]);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("файл не догрузился");

    // Поиск: по тексту и по имени файла, без учёта регистра.
    let found: Vec<String> = bob.search(a_of_b, "ВСТРЕЧ").unwrap().into_iter().map(|m| m.text).collect();
    assert_eq!(found, vec!["встречаемся в 7".to_string()]);
    assert_eq!(bob.search(a_of_b, "аренды").unwrap().len(), 1);
    assert!(bob.search(a_of_b, "   ").unwrap().is_empty());

    // Без звука — помнится и после перезапуска.
    bob.set_muted(a_of_b, true).unwrap();
    let muted = |e: &Engine, id| e.contacts().unwrap().into_iter().find(|c| c.id == id).unwrap().muted;
    assert!(muted(&bob, a_of_b) && !muted(&alice, b_of_a));
    finish(vec![alice, bob]).await;
    let bob = Engine::start(db.open(), config(&relay.url)).await.unwrap();
    assert!(muted(&bob, a_of_b));
    let after: Vec<_> = bob.messages(a_of_b, None, 50).unwrap();
    assert!(after.iter().any(|m| m.reply.is_some()), "ответ с цитатой пережил перезапуск");
    finish(vec![bob]).await;
}

/// Ждёт, пока условие не станет верным (опрос раз в 100 мс, до 10 с).
async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    timeout(Duration::from_secs(10), async {
        while !ok() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("не дождались: {what}"))
}

fn group_of(e: &Engine, g: ContactId) -> Option<opal_engine::GroupInfo> {
    e.groups().unwrap().into_iter().find(|x| x.id == g)
}

async fn group_text(rx: &mut Receiver<EngineEvent>, text: &str) -> opal_engine::Message {
    let text = text.to_string();
    expect(rx, &text.clone(), move |e| match e {
        EngineEvent::Message(m) if !m.outgoing && m.text == text => Some(m.clone()),
        _ => None,
    })
    .await
}

#[tokio::test]
async fn group_invite_chat_remove_leave_and_restart() {
    let relay = support::start().await;
    let (da, db, dc) = (TempDb::new("ga"), TempDb::new("gb"), TempDb::new("gc"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let carol = Engine::start(dc.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx, mut c_rx) = (alice.subscribe(), bob.subscribe(), carol.subscribe());
    let (b_of_a, _) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;
    let (c_of_a, _) = introduce(&alice, &mut a_rx, &carol, &mut c_rx).await;
    let (ka, kb, kc) = (alice.identity_key(), bob.identity_key(), carol.identity_key());

    // Алиса создаёт группу и зовёт обоих; Боб и Кэрол друг друга не знают.
    let g = alice.create_group("  Поход\n", "Алиса").unwrap();
    assert!(alice.is_group(g) && !alice.is_group(b_of_a));
    let info = group_of(&alice, g).unwrap();
    assert_eq!((info.name.as_str(), info.admin, info.members.len()), ("Поход", true, 1));
    assert!(alice.create_group("   ", "Алиса").is_err(), "без названия нельзя");

    for (who, rx, contact) in [(&bob, &mut b_rx, b_of_a), (&carol, &mut c_rx, c_of_a)] {
        alice.invite_to_group(g, contact).await.unwrap();
        expect(rx, "приглашение в группу", |e| matches!(e, EngineEvent::GroupInvited { group } if *group == g).then_some(())).await;
        let inv = who.group_invites().unwrap();
        assert_eq!(inv.len(), 1);
        assert_eq!((inv[0].group, inv[0].name.as_str(), inv[0].from_name.as_str()), (g, "Поход", "Алиса"));
        let nick = if contact == b_of_a { "Боб" } else { "Кэрол" };
        who.accept_group_invite(g, nick).await.unwrap();
        assert!(who.group_invites().unwrap().is_empty());
    }
    until("все трое в группе у всех", || {
        [&alice, &bob, &carol].iter().all(|e| group_of(e, g).is_some_and(|x| !x.joining && x.members.len() == 3))
    })
    .await;
    let at_bob = group_of(&bob, g).unwrap();
    assert!(!at_bob.admin);
    let carol_at_bob = at_bob.members.iter().find(|m| m.identity == kc).unwrap();
    assert_eq!(carol_at_bob.nick, "Кэрол");
    assert!(carol_at_bob.contact.is_none(), "Кэрол Бобу не контакт — её представил создатель");
    assert!(at_bob.members.iter().any(|m| m.identity == ka && m.admin && m.contact.is_some()));
    assert!(at_bob.members.iter().any(|m| m.identity == kb && m.me));

    // Переписка: одно сообщение видят все, автор известен.
    alice.send(g, "всем привет").await.unwrap();
    let m = group_text(&mut b_rx, "всем привет").await;
    assert_eq!(m.author, Some(ka));
    assert_eq!(group_text(&mut c_rx, "всем привет").await.author, Some(ka));
    carol.send(g, "привет от Кэрол").await.unwrap();
    let from_carol = group_text(&mut b_rx, "привет от Кэрол").await;
    assert_eq!(from_carol.author, Some(kc));
    group_text(&mut a_rx, "привет от Кэрол").await;

    // Ответ Боба на сообщение Кэрол: у Кэрол цитата своя.
    bob.send_reply(g, "и тебе", Some(from_carol.seq)).await.unwrap();
    let r = group_text(&mut c_rx, "и тебе").await.reply.unwrap();
    assert!(r.mine && r.quote == "привет от Кэрол");
    let r = group_text(&mut a_rx, "и тебе").await.reply.unwrap();
    assert!(!r.mine && r.author == Some(kc), "у Алисы цитата Кэрол с её ключом");

    // Правка доходит до всех.
    let typo = bob.send(g, "выходим в 8").await.unwrap();
    group_text(&mut a_rx, "выходим в 8").await;
    group_text(&mut c_rx, "выходим в 8").await;
    bob.edit(g, typo.seq, "выходим в 9").await.unwrap();
    for rx in [&mut a_rx, &mut c_rx] {
        let e = expect(rx, "правка в группе", |e| match e {
            EngineEvent::Edited(m) => Some(m.clone()),
            _ => None,
        })
        .await;
        assert_eq!((e.text.as_str(), e.edited), ("выходим в 9", true));
    }

    // Таймер и переименование — только создатель.
    assert!(matches!(bob.set_timer(g, 3600).await, Err(opal_engine::EngineError::NotAdmin)));
    assert!(bob.rename(g, "Мой поход").await.is_err());
    alice.rename(g, "Поход в горы").await.unwrap();
    until("новое название у Кэрол", || group_of(&carol, g).is_some_and(|x| x.name == "Поход в горы")).await;
    // Боб не создатель — позвать никого не может.
    assert!(bob.invite_to_group(g, ContactId::random()).await.is_err());

    // Кэрол удаляют: она это видит и новых сообщений не получает.
    alice.remove_from_group(g, kc).await.unwrap();
    until("Кэрол вне группы", || group_of(&carol, g).is_some_and(|x| x.left)).await;
    until("у Боба двое", || group_of(&bob, g).is_some_and(|x| x.members.len() == 2)).await;
    assert!(carol.send(g, "я ещё тут?").await.is_err(), "удалённая не пишет");
    alice.send(g, "без Кэрол").await.unwrap();
    group_text(&mut b_rx, "без Кэрол").await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!carol.messages(g, None, 50).unwrap().iter().any(|m| m.text == "без Кэрол"), "новый секрет Кэрол не знает");

    // Боб перезапускается: группа и переписка на месте, новые сообщения доходят.
    finish(vec![bob]).await;
    alice.send(g, "пока ты спал").await.unwrap();
    let bob = Engine::start(db.open(), config(&relay.url)).await.unwrap();
    let mut b_rx = bob.subscribe();
    until("сообщение после перезапуска", || bob.messages(g, None, 50).unwrap().iter().any(|m| m.text == "пока ты спал")).await;
    assert!(bob.messages(g, None, 50).unwrap().iter().any(|m| m.text == "выходим в 9" && m.edited));
    bob.send(g, "я вернулся").await.unwrap();
    group_text(&mut a_rx, "я вернулся").await;

    // Боб выходит сам; потом Алиса распускает группу.
    bob.leave_group(g).await.unwrap();
    until("у Алисы одна", || group_of(&alice, g).is_some_and(|x| x.members.len() == 1)).await;
    assert!(group_of(&bob, g).unwrap().left);
    bob.delete_group(g).await.unwrap();
    assert!(group_of(&bob, g).is_none() && bob.messages(g, None, 50).unwrap().is_empty());
    let _ = &mut b_rx;
    alice.delete_group(g).await.unwrap();
    assert!(alice.groups().unwrap().is_empty());
    finish(vec![alice, bob, carol]).await;
}

fn waiting(e: &Engine) -> Vec<bool> {
    e.contacts().unwrap().iter().map(|c| c.waiting).collect()
}

async fn outgoing(rx: &mut Receiver<EngineEvent>, text: &str) {
    expect(rx, text, |e| match e {
        EngineEvent::Message(m) if m.outgoing && m.text == text => Some(()),
        _ => None,
    })
    .await
}

#[tokio::test]
async fn linked_laptop_talks_with_bob_and_can_be_unlinked() {
    let relay = support::start().await;
    let (da, db, dl) = (TempDb::new("da"), TempDb::new("db"), TempDb::new("dl"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let laptop = Engine::start(dl.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx, mut l_rx) = (alice.subscribe(), bob.subscribe(), laptop.subscribe());
    let (b_of_a, a_of_b) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    // Ноутбук показывает ссылку; телефон Алисы её принимает.
    let link = laptop.device_link().unwrap();
    assert!(link.starts_with("opal://link#opald1"));
    assert!(alice.device_link().is_err(), "у Алисы уже есть переписки — её камень не привязать");
    assert!(laptop.pending_invites().unwrap().is_empty(), "ссылка привязки — не приглашение");
    alice.link_device(&link, "Ноутбук").await.unwrap();
    until("устройства друг о друге", || {
        let (a, l) = (alice.devices().unwrap(), laptop.devices().unwrap());
        a.main && a.list.len() == 2 && !l.main && l.list.len() == 2
    })
    .await;
    assert!(alice.devices().unwrap().list.iter().any(|d| !d.this && d.name == "Ноутбук"));

    // Контакт Боба приезжает на ноутбук и оживает, когда Боб отзовётся.
    until("Боб на ноутбуке", || waiting(&laptop) == vec![false]).await;
    until("Боб знает оба устройства", || bob.contacts().unwrap()[0].devices == 2).await;
    let l_bob = laptop.contacts().unwrap()[0].clone();
    assert_eq!(l_bob.id, b_of_a, "тот же чат, что на телефоне");
    assert_eq!(l_bob.safety_code, bob.contacts().unwrap()[0].safety_code, "код безопасности один на все устройства");
    assert!(matches!(laptop.create_invite("кто-то"), Err(opal_engine::EngineError::NotMain)));
    assert!(matches!(laptop.create_group("Группа", "Алиса"), Err(opal_engine::EngineError::NotMain)));

    // Боб пишет одно сообщение — читают оба устройства.
    bob.send(a_of_b, "обоим").await.unwrap();
    incoming(&mut a_rx, "обоим").await;
    incoming(&mut l_rx, "обоим").await;
    // Самое длинное сообщение тоже одно событие на оба устройства (и копия своим).
    let long = "я".repeat(opal_engine::MAX_TEXT / 2);
    bob.send(a_of_b, &long).await.unwrap();
    incoming(&mut a_rx, &long).await;
    incoming(&mut l_rx, &long).await;
    let long2 = "ю".repeat(opal_engine::MAX_TEXT / 2);
    laptop.send(b_of_a, &long2).await.unwrap();
    incoming(&mut b_rx, &long2).await;
    outgoing(&mut a_rx, &long2).await;
    // С ноутбука — Бобу, а телефон видит своё отправленное.
    laptop.send(b_of_a, "с ноутбука").await.unwrap();
    incoming(&mut b_rx, "с ноутбука").await;
    outgoing(&mut a_rx, "с ноутбука").await;
    alice.send(b_of_a, "с телефона").await.unwrap();
    incoming(&mut b_rx, "с телефона").await;
    outgoing(&mut l_rx, "с телефона").await;

    // Ноутбук перезапускается и всё помнит.
    finish(vec![laptop]).await;
    let laptop = Engine::start(dl.open(), config(&relay.url)).await.unwrap();
    let mut l_rx = laptop.subscribe();
    assert_eq!(laptop.devices().unwrap().list.len(), 2);
    // Имя, данное на главном, ноутбук показывает и у себя.
    assert!(laptop.devices().unwrap().list.iter().any(|d| d.this && d.name == "Ноутбук"));
    bob.send(a_of_b, "после перезапуска").await.unwrap();
    incoming(&mut l_rx, "после перезапуска").await;
    incoming(&mut a_rx, "после перезапуска").await;

    // Отвязка: пара переезжает, ноутбук больше ничего не получает.
    let laptop_key = laptop.identity_key();
    assert!(matches!(laptop.unlink_device(alice.identity_key()).await, Err(opal_engine::EngineError::NotMain)));
    alice.unlink_device(laptop_key).await.unwrap();
    until("ноутбук отвязан", || laptop.devices().unwrap().removed).await;
    until("Боб забыл ноутбук", || bob.contacts().unwrap()[0].devices == 1).await;
    assert_eq!(alice.devices().unwrap().list.len(), 1);
    bob.send(a_of_b, "только телефону").await.unwrap();
    incoming(&mut a_rx, "только телефону").await;
    alice.send(b_of_a, "телефон на новом адресе").await.unwrap();
    incoming(&mut b_rx, "телефон на новом адресе").await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let seen: Vec<String> = laptop.messages(b_of_a, None, 50).unwrap().into_iter().map(|m| m.text).collect();
    assert!(!seen.iter().any(|t| t == "только телефону" || t == "телефон на новом адресе"), "отвязанный не читает: {seen:?}");
    finish(vec![alice, bob, laptop]).await;
}

/// Можно ли уже писать в группу (ключ устройства в составе).
async fn can_write(e: &Engine, g: ContactId, text: &str) -> bool {
    e.send(g, text).await.is_ok()
}

#[tokio::test]
async fn groups_follow_the_person_to_a_linked_laptop() {
    let relay = support::start().await;
    let (da, db, dl) = (TempDb::new("gda"), TempDb::new("gdb"), TempDb::new("gdl"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let laptop = Engine::start(dl.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx, mut l_rx) = (alice.subscribe(), bob.subscribe(), laptop.subscribe());
    let (b_of_a, a_of_b) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;

    // Группа Алисы с Бобом — ещё до ноутбука.
    let g1 = alice.create_group("Дом", "Алиса").unwrap();
    alice.invite_to_group(g1, b_of_a).await.unwrap();
    expect(&mut b_rx, "приглашение", |e| matches!(e, EngineEvent::GroupInvited { group } if *group == g1).then_some(())).await;
    bob.accept_group_invite(g1, "Боб").await.unwrap();
    until("Боб в группе", || group_of(&bob, g1).is_some_and(|x| !x.joining && x.members.len() == 2)).await;

    alice.link_device(&laptop.device_link().unwrap(), "Ноутбук").await.unwrap();
    until("Боб на ноутбуке", || waiting(&laptop) == vec![false]).await;
    until("группа на ноутбуке", || group_of(&laptop, g1).is_some_and(|x| x.members.len() == 2 && !x.admin)).await;
    // Пишет, когда создатель (телефон) внёс ключ ноутбука в состав.
    let mut ok = false;
    for _ in 0..50 {
        if can_write(&laptop, g1, "в дом с ноутбука").await {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(ok, "ключ ноутбука так и не попал в состав");
    let m = group_text(&mut b_rx, "в дом с ноутбука").await;
    assert_eq!(m.author, Some(alice.identity_key()), "для Боба это Алиса, а не какое-то устройство");
    outgoing(&mut a_rx, "в дом с ноутбука").await;
    assert_eq!(group_of(&bob, g1).unwrap().members.len(), 2, "Алиса одна, хоть и с двумя ключами");
    bob.send(g1, "Бобу видно").await.unwrap();
    group_text(&mut a_rx, "Бобу видно").await;
    group_text(&mut l_rx, "Бобу видно").await;
    alice.send(g1, "с телефона в дом").await.unwrap();
    group_text(&mut b_rx, "с телефона в дом").await;
    outgoing(&mut l_rx, "с телефона в дом").await;
    // Составом распоряжается только телефон.
    assert!(matches!(laptop.invite_to_group(g1, b_of_a).await, Err(opal_engine::EngineError::NotMain)));

    // Группа Боба: зовёт Алису, отвечает телефон, ноутбук получает её от телефона.
    let g2 = bob.create_group("Работа", "Боб").unwrap();
    bob.invite_to_group(g2, a_of_b).await.unwrap();
    expect(&mut a_rx, "приглашение у телефона", |e| matches!(e, EngineEvent::GroupInvited { group } if *group == g2).then_some(())).await;
    assert!(laptop.group_invites().unwrap().is_empty(), "приглашения — только на главном");
    alice.accept_group_invite(g2, "Алиса").await.unwrap();
    until("группа Боба на ноутбуке", || group_of(&laptop, g2).is_some_and(|x| !x.joining)).await;
    let mut ok = false;
    for _ in 0..50 {
        if can_write(&laptop, g2, "в работу с ноутбука").await {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(ok, "Боб так и не внёс ключ ноутбука");
    group_text(&mut b_rx, "в работу с ноутбука").await;

    // Отвязка: ноутбук выпадает из обеих групп (новый секрет у обеих).
    alice.unlink_device(laptop.identity_key()).await.unwrap();
    until("ноутбук отвязан", || laptop.devices().unwrap().removed).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    bob.send(g1, "после отвязки дом").await.unwrap();
    bob.send(g2, "после отвязки работа").await.unwrap();
    group_text(&mut a_rx, "после отвязки дом").await;
    group_text(&mut a_rx, "после отвязки работа").await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    for g in [g1, g2] {
        let seen: Vec<String> = laptop.messages(g, None, 50).unwrap().into_iter().map(|m| m.text).collect();
        assert!(!seen.iter().any(|t| t.starts_with("после отвязки")), "отвязанный читает группу: {seen:?}");
    }
    finish(vec![alice, bob, laptop]).await;
}

/// Релей, который можно «уронить»: пересылает соединения на тестовый, пока жив,
/// а после `kill` рвёт и их, и все новые.
async fn killable(backend: &str) -> (String, tokio::sync::watch::Sender<bool>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let backend = backend.trim_start_matches("ws://").to_string();
    let (kill, killed) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            if *killed.borrow() {
                continue;
            }
            let backend = backend.clone();
            let mut killed = killed.clone();
            tokio::spawn(async move {
                let Ok(mut server) = tokio::net::TcpStream::connect(&backend).await else { return };
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut client, &mut server) => {}
                    _ = killed.wait_for(|k| *k) => {}
                }
            });
        }
    });
    (url, kill)
}

/// Релей пары умер, когда у Алисы уже есть ноутбук: главное переезжает на
/// запасной и передаёт новый список ноутбуку — он слушает и пишет там же.
#[tokio::test]
async fn linked_laptop_follows_pair_to_spare_relay() {
    let good = support::start().await;
    let spare = support::start().await;
    let backend = support::start().await;
    let (flaky, kill) = killable(&backend.url).await;
    let cfg = || {
        let mut c = EngineConfig::new(NetworkMode::DirectWithConsent);
        c.relays = vec!["wss://good.invalid".into(), "wss://flaky.invalid".into()];
        c.spare_relays = vec!["wss://spare.invalid".into()];
        c.relay_map = vec![
            ("wss://good.invalid".into(), good.url.clone()),
            ("wss://flaky.invalid".into(), flaky.clone()),
            ("wss://spare.invalid".into(), spare.url.clone()),
        ];
        c.reconnect_min = Duration::from_millis(100);
        c.reconnect_max = Duration::from_millis(400);
        c.relay_retry = Duration::from_millis(150);
        c.tick = Duration::from_millis(200);
        c.mend_every = Duration::from_millis(300);
        c.relay_dead_after = Duration::ZERO;
        c.cover_every = None;
        c.new_chat_timer = 0;
        c
    };
    let (da, db, dl) = (TempDb::new("ra"), TempDb::new("rb"), TempDb::new("rl"));
    let alice = Engine::start(da.create(), cfg()).await.unwrap();
    let bob = Engine::start(db.create(), cfg()).await.unwrap();
    let laptop = Engine::start(dl.create(), cfg()).await.unwrap();
    let (mut a_rx, mut b_rx, mut l_rx) = (alice.subscribe(), bob.subscribe(), laptop.subscribe());
    let (b_of_a, a_of_b) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;
    alice.link_device(&laptop.device_link().unwrap(), "Ноутбук").await.unwrap();
    until("Боб на ноутбуке", || waiting(&laptop) == vec![false]).await;

    // Теперь релей падает: чинит только телефон, ноутбук узнаёт от него.
    kill.send(true).unwrap();
    let on_spare = |e: &EngineEvent| match e {
        EngineEvent::Relay { contact, relay, connected: true } if *contact == b_of_a && *relay == spare.url => Some(()),
        _ => None,
    };
    expect(&mut l_rx, "ноутбук слушает запасной", on_spare).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    bob.send(a_of_b, "через запасной").await.unwrap();
    incoming(&mut a_rx, "через запасной").await;
    incoming(&mut l_rx, "через запасной").await;
    finish(vec![alice, bob, laptop]).await;

    let expected = vec!["wss://good.invalid".to_string(), "wss://spare.invalid".to_string()];
    let at_laptop = dl.open().contact(b_of_a).unwrap().unwrap();
    assert_eq!(at_laptop.relays, expected, "ноутбук читает там же, где телефон");
    assert_eq!(at_laptop.peer_relays, expected, "и пишет туда, где читает Боб");
}

/// Группа: потерянную часть фото участник просит заново (отвечает только автор),
/// а своё сообщение автор удаляет у всех.
#[tokio::test]
async fn group_asks_lost_part_and_deletes_for_everyone() {
    let relay = support::start().await;
    let (da, db) = (TempDb::new("ga2"), TempDb::new("gb2"));
    let mut ca = config(&relay.url);
    ca.lose_parts = vec![1];
    let mut cb = config(&relay.url);
    cb.repair_after = Duration::from_millis(500);
    let alice = Engine::start(da.create(), ca).await.unwrap();
    let bob = Engine::start(db.create(), cb).await.unwrap();
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let (b_of_a, _) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;
    let g = alice.create_group("Фото", "Алиса").unwrap();
    alice.invite_to_group(g, b_of_a).await.unwrap();
    expect(&mut b_rx, "приглашение", |e| matches!(e, EngineEvent::GroupInvited { group } if *group == g).then_some(())).await;
    bob.accept_group_invite(g, "Боб").await.unwrap();
    until("оба в группе", || [&alice, &bob].iter().all(|e| group_of(e, g).is_some_and(|x| !x.joining && x.members.len() == 2))).await;

    let size = opal_store::MEDIA_CHUNK as usize * 3 + 77;
    let data: Vec<u8> = (0..size).map(|i| (i * 7 % 253) as u8).collect();
    let draft = opal_engine::MediaDraft {
        kind: opal_engine::MediaKind::Photo,
        data: data.clone(),
        width: 10,
        height: 10,
        duration_ms: 0,
        thumb: Vec::new(),
        caption: String::new(),
        name: String::new(),
    };
    alice.send_media(g, draft).await.unwrap();
    let got = expect(&mut b_rx, "фото в группе", |e| match e {
        EngineEvent::Message(m) if m.contact == g && m.media.is_some() => Some(m.clone()),
        _ => None,
    })
    .await;
    expect(&mut b_rx, "потерянная часть дошла по просьбе", |e| match e {
        EngineEvent::Progress { seq, done, total, .. } if *seq == got.seq && done == total => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(bob.media(g, got.seq).unwrap().unwrap().as_slice(), &data[..]);

    // Боб пишет и удаляет у всех; Алиса стирает. Чужое удалить у всех нельзя.
    let mine = bob.send(g, "передумал").await.unwrap();
    let at_alice = group_text(&mut a_rx, "передумал").await;
    bob.delete_message(g, mine.seq, true).await.unwrap();
    expect(&mut a_rx, "удалено у Алисы", |e| match e {
        EngineEvent::Deleted { contact, seq } if *contact == g && *seq == at_alice.seq => Some(()),
        _ => None,
    })
    .await;
    assert!(!alice.messages(g, None, 50).unwrap().iter().any(|m| m.text == "передумал"));
    finish(vec![alice, bob]).await;
}

/// Реакции в паре и в группе, копии на другое моё устройство, закреплённые чаты.
#[tokio::test]
async fn reactions_and_pinned_chats() {
    let relay = support::start().await;
    let (da, db, dl) = (TempDb::new("xa"), TempDb::new("xb"), TempDb::new("xl"));
    let alice = Engine::start(da.create(), config(&relay.url)).await.unwrap();
    let bob = Engine::start(db.create(), config(&relay.url)).await.unwrap();
    let laptop = Engine::start(dl.create(), config(&relay.url)).await.unwrap();
    let (mut a_rx, mut b_rx, mut l_rx) = (alice.subscribe(), bob.subscribe(), laptop.subscribe());
    let (b_of_a, a_of_b) = introduce(&alice, &mut a_rx, &bob, &mut b_rx).await;
    alice.link_device(&laptop.device_link().unwrap(), "Laptop").await.unwrap();
    until("Bob on laptop", || waiting(&laptop) == vec![false]).await;

    let sent = bob.send(a_of_b, "hi").await.unwrap();
    incoming(&mut a_rx, "hi").await;
    incoming(&mut l_rx, "hi").await;
    let at_alice = alice.messages(b_of_a, None, 50).unwrap().into_iter().find(|m| m.text == "hi").unwrap();
    assert!(alice.react(b_of_a, at_alice.seq, "LOL").await.is_err(), "only the fixed set");
    alice.react(b_of_a, at_alice.seq, "👍").await.unwrap();
    let reacted = |e: &EngineEvent, emoji: &str, mine: bool| match e {
        EngineEvent::Edited(m) if m.reactions.iter().any(|r| r.emoji == emoji && r.mine == mine) => Some(()),
        _ => None,
    };
    expect(&mut b_rx, "Bob sees the reaction", |e| reacted(e, "👍", false)).await;
    expect(&mut l_rx, "laptop sees it as mine", |e| reacted(e, "👍", true)).await;
    // Changing replaces, empty removes.
    alice.react(b_of_a, at_alice.seq, "🔥").await.unwrap();
    expect(&mut b_rx, "Bob sees the change", |e| reacted(e, "🔥", false)).await;
    let at_bob = bob.messages(a_of_b, None, 50).unwrap().into_iter().find(|m| m.seq == sent.seq).unwrap();
    assert_eq!(at_bob.reactions.len(), 1);
    alice.react(b_of_a, at_alice.seq, "").await.unwrap();
    expect(&mut b_rx, "Bob sees it removed", |e| match e {
        EngineEvent::Edited(m) if m.seq == sent.seq && m.reactions.is_empty() => Some(()),
        _ => None,
    })
    .await;
    // The first message (sent with the invite answer) can be reacted to as well.
    let first = alice.messages(b_of_a, None, 50).unwrap().into_iter().find(|m| m.text == "Привет, это Боб!").unwrap();
    alice.react(b_of_a, first.seq, "❤️").await.unwrap();
    expect(&mut b_rx, "Bob sees the reaction on his first message", |e| reacted(e, "❤️", false)).await;

    // Group: Bob reacts to Alice's message, everyone sees it.
    let g = alice.create_group("G", "Alice").unwrap();
    alice.invite_to_group(g, b_of_a).await.unwrap();
    expect(&mut b_rx, "invite", |e| matches!(e, EngineEvent::GroupInvited { group } if *group == g).then_some(())).await;
    bob.accept_group_invite(g, "Bob").await.unwrap();
    until("group ready", || {
        [&alice, &bob].iter().all(|e| group_of(e, g).is_some_and(|x| !x.joining && x.members.len() == 2))
            && can_write_now(&laptop, g)
    })
    .await;
    alice.send(g, "vote").await.unwrap();
    let m = group_text(&mut b_rx, "vote").await;
    bob.react(g, m.seq, "❤️").await.unwrap();
    expect(&mut a_rx, "Alice sees the group reaction", |e| reacted(e, "❤️", false)).await;
    expect(&mut l_rx, "laptop too", |e| reacted(e, "❤️", false)).await;

    // Pinned chats: per device, deleted chats free their place.
    alice.set_pinned(g, true).unwrap();
    alice.set_pinned(b_of_a, true).unwrap();
    assert_eq!(alice.pinned().unwrap(), vec![g, b_of_a]);
    alice.set_pinned(g, false).unwrap();
    assert_eq!(alice.pinned().unwrap(), vec![b_of_a]);
    assert!(laptop.pinned().unwrap().is_empty());
    finish(vec![alice, bob, laptop]).await;
}

fn can_write_now(e: &Engine, g: ContactId) -> bool {
    group_of(e, g).is_some()
}
