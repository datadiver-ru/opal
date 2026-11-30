//! Сквозной сценарий через настоящий WebSocket и тестовый релей:
//! приглашение → первое сообщение → переписка, всё через события Nostr.

mod support;

use std::time::Duration;

use nostr::prelude::*;
use opal_core::{Identity, Invite};
use opal_transport::envelope::{self, DEFAULT_TTL_SECS};
use opal_transport::{Incoming, RelayConnection};
use tokio::time::timeout;

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// Ждёт следующее событие по подписке (пропуская EOSE и прочее).
async fn next_event<S>(conn: &mut RelayConnection<S>) -> Event
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    timeout(Duration::from_secs(10), async {
        loop {
            if let Incoming::Event { event, .. } = conn.recv().await.unwrap() {
                return *event;
            }
        }
    })
    .await
    .expect("событие не пришло")
}

#[tokio::test]
async fn invite_and_chat_through_relay() {
    let relay = support::start().await;
    let t = now();

    // --- A создаёт приглашение и начинает слушать адреса первого сообщения.
    let mut alice = Identity::generate();
    let (invite, pending) = alice.create_invite(vec!["wss://relay.example".into()], t, 3600).unwrap();
    let mut a_conn = RelayConnection::connect_direct(&relay.url).await.unwrap();
    let sub = SubscriptionId::new("a");
    a_conn.subscribe(&sub, envelope::filter_for(&pending.listening_addresses(t), t)).await.unwrap();

    // --- B сканирует QR (текст), принимает приглашение и публикует первое сообщение.
    let bob = Identity::generate();
    let scanned = Invite::parse(&invite.to_link().unwrap()).unwrap();
    let (mut b_conv, first) = bob.accept_invite(&scanned, b"privet!", t).unwrap();
    let mut b_conn = RelayConnection::connect_direct(&relay.url).await.unwrap();
    b_conn.publish(&envelope::wrap(&first, t, DEFAULT_TTL_SECS).unwrap()).await.unwrap();

    // --- A получает событие, вскрывает конверт и завершает установку сессии.
    let ev = next_event(&mut a_conn).await;
    let body = pending
        .listening_addresses(t)
        .iter()
        .find_map(|addr| envelope::unwrap(&ev, addr).ok())
        .expect("конверт для одного из адресов приглашения");
    let (mut a_conv, text) = alice.complete_invite(&pending, &body, t).unwrap();
    assert_eq!(text, b"privet!");

    // --- Дальше: подписки на адреса пары, переписка в обе стороны.
    a_conn.unsubscribe(&sub).await.unwrap();
    let a_sub = SubscriptionId::new("a-pair");
    a_conn.subscribe(&a_sub, envelope::filter_for(&a_conv.listening_addresses(t), t)).await.unwrap();
    let b_sub = SubscriptionId::new("b-pair");
    b_conn.subscribe(&b_sub, envelope::filter_for(&b_conv.listening_addresses(t), t)).await.unwrap();

    for i in 0..3 {
        let p = a_conv.encrypt(format!("A {i}").as_bytes(), t).unwrap();
        a_conn.publish(&envelope::wrap(&p, t, DEFAULT_TTL_SECS).unwrap()).await.unwrap();
        let ev = next_event(&mut b_conn).await;
        let body = b_conv.listening_addresses(t).iter().find_map(|a| envelope::unwrap(&ev, a).ok()).unwrap();
        assert_eq!(b_conv.decrypt(&body).unwrap(), format!("A {i}").as_bytes());

        let p = b_conv.encrypt(format!("B {i}").as_bytes(), t).unwrap();
        b_conn.publish(&envelope::wrap(&p, t, DEFAULT_TTL_SECS).unwrap()).await.unwrap();
        let ev = next_event(&mut a_conn).await;
        let body = a_conv.listening_addresses(t).iter().find_map(|a| envelope::unwrap(&ev, a).ok()).unwrap();
        assert_eq!(a_conv.decrypt(&body).unwrap(), format!("B {i}").as_bytes());
    }

    // --- Что видел релей: 7 событий kind 1059, у каждого свой одноразовый автор,
    //     ни одного ключа личности A или B.
    let seen = relay.store.lock().unwrap().clone();
    assert_eq!(seen.len(), 7);
    let mut authors: Vec<_> = seen.iter().map(|e| e.pubkey).collect();
    authors.sort();
    authors.dedup();
    assert_eq!(authors.len(), 7, "у каждого пакета свой одноразовый подписант");
    let a_id = hex(&alice.identity_key());
    let b_id = hex(&bob.identity_key());
    for e in &seen {
        assert_eq!(e.kind, Kind::GiftWrap);
        let json = e.as_json();
        assert!(!json.contains(&a_id) && !json.contains(&b_id), "ключи личности не должны попадать на релей");
    }
}

#[tokio::test]
async fn offline_recipient_gets_stored_messages() {
    // B отправил, пока A была офлайн; A подключилась позже и забрала сохранённое.
    let relay = support::start().await;
    let t = now();
    let mut alice = Identity::generate();
    let (invite, pending) = alice.create_invite(vec!["wss://relay.example".into()], t, 3600).unwrap();

    let (_, first) = Identity::generate().accept_invite(&invite, b"poka tebya ne bylo", t).unwrap();
    let mut b_conn = RelayConnection::connect_direct(&relay.url).await.unwrap();
    b_conn.publish(&envelope::wrap(&first, t, DEFAULT_TTL_SECS).unwrap()).await.unwrap();
    b_conn.close().await;

    let mut a_conn = RelayConnection::connect_direct(&relay.url).await.unwrap();
    a_conn.subscribe(&SubscriptionId::new("late"), envelope::filter_for(&pending.listening_addresses(t), t)).await.unwrap();
    let ev = next_event(&mut a_conn).await;
    let body = pending.listening_addresses(t).iter().find_map(|a| envelope::unwrap(&ev, a).ok()).unwrap();
    let (_, text) = alice.complete_invite(&pending, &body, t).unwrap();
    assert_eq!(text, b"poka tebya ne bylo");
}

#[tokio::test]
async fn relay_rejection_is_reported() {
    let relay = support::start().await;
    let mut conn = RelayConnection::connect_direct(&relay.url).await.unwrap();
    let p = opal_core::Packet { address: [5; 32], body: b"x".to_vec() };
    let ev = envelope::wrap(&p, now(), 60).unwrap();
    let mut json: serde_json::Value = serde_json::from_str(&ev.as_json()).unwrap();
    json["content"] = serde_json::Value::String("подделка".into());
    let forged = Event::from_json(json.to_string()).unwrap();
    assert!(matches!(conn.publish(&forged).await, Err(opal_transport::TransportError::Rejected(_))));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
