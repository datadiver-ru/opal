//! Пул релеев на двух тестовых релеях: отправка на оба, приём без дублей,
//! и обычное соединение не теряет входящие, пока ждёт подтверждения своей отправки.

mod support;

use std::time::Duration;

use nostr::prelude::*;
use opal_core::Packet;
use opal_transport::envelope::{self, DEFAULT_TTL_SECS};
use opal_transport::{Incoming, PoolMessage, RelayConnection, RelayPool};
use tokio::time::timeout;

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

async fn pool_on(urls: &[&str]) -> RelayPool {
    let mut pool = RelayPool::new();
    for url in urls {
        pool.add(RelayConnection::connect_direct(url).await.unwrap());
    }
    pool
}

/// Ждёт EOSE от `n` релеев по подписке.
async fn wait_eose(pool: &mut RelayPool, sub: &SubscriptionId, n: usize) {
    let mut got = 0;
    timeout(Duration::from_secs(5), async {
        while got < n {
            if let Some(PoolMessage::EndOfStored { subscription, .. }) = pool.next().await {
                if &subscription == sub {
                    got += 1;
                }
            }
        }
    })
    .await
    .expect("EOSE не пришёл");
}

/// Следующее событие из пула или `None`, если за `limit` ничего не пришло.
async fn next_event(pool: &mut RelayPool, limit: Duration) -> Option<(String, Event)> {
    timeout(limit, async {
        loop {
            match pool.next().await {
                Some(PoolMessage::Event { relay, event, .. }) => return Some((relay, *event)),
                Some(_) => continue,
                None => return None,
            }
        }
    })
    .await
    .ok()
    .flatten()
}

#[tokio::test]
async fn publishes_everywhere_and_drops_duplicates() {
    let r1 = support::start().await;
    let r2 = support::start().await;
    let t = now();
    let addr = [7u8; 32];

    let mut alice = pool_on(&[&r1.url, &r2.url]).await;
    let sub = SubscriptionId::new("in");
    alice.subscribe(&sub, envelope::filter_for(&[addr], t)).await;
    wait_eose(&mut alice, &sub, 2).await;

    let mut bob = pool_on(&[&r1.url, &r2.url]).await;
    let event = envelope::wrap(&Packet { address: addr, body: b"hello".to_vec() }, t, DEFAULT_TTL_SECS).unwrap();
    let report = bob.publish(&event).await;
    assert_eq!(report.accepted.len(), 2, "оба релея должны принять: {:?}", report.failed);

    // Событие лежит на обоих релеях, но к Алисе приходит один раз.
    assert_eq!(r1.store.lock().unwrap().len(), 1);
    assert_eq!(r2.store.lock().unwrap().len(), 1);
    let (_, got) = next_event(&mut alice, Duration::from_secs(5)).await.expect("событие не пришло");
    assert_eq!(got.id, event.id);
    assert_eq!(envelope::unwrap(&got, &addr).unwrap(), b"hello");
    assert!(next_event(&mut alice, Duration::from_millis(500)).await.is_none(), "дубль с второго релея");
}

#[tokio::test]
async fn own_events_are_not_echoed_back() {
    let r = support::start().await;
    let t = now();
    let addr = [9u8; 32];
    let mut pool = pool_on(&[&r.url]).await;
    let sub = SubscriptionId::new("self");
    pool.subscribe(&sub, envelope::filter_for(&[addr], t)).await;
    wait_eose(&mut pool, &sub, 1).await;

    let event = envelope::wrap(&Packet { address: addr, body: b"me".to_vec() }, t, DEFAULT_TTL_SECS).unwrap();
    assert!(pool.publish(&event).await.delivered());
    assert!(next_event(&mut pool, Duration::from_millis(500)).await.is_none());
}

#[tokio::test]
async fn publish_keeps_incoming_events() {
    // A подписана и сама отправляет; событие B приходит, пока A ждёт свой OK.
    let r = support::start().await;
    let t = now();
    let addr = [3u8; 32];
    let mut a = RelayConnection::connect_direct(&r.url).await.unwrap();
    let sub = SubscriptionId::new("a");
    a.subscribe(&sub, envelope::filter_for(&[addr], t)).await.unwrap();
    assert!(matches!(a.recv().await.unwrap(), Incoming::EndOfStored(_)));

    let mut b = RelayConnection::connect_direct(&r.url).await.unwrap();
    let from_b = envelope::wrap(&Packet { address: addr, body: b"from b".to_vec() }, t, DEFAULT_TTL_SECS).unwrap();
    b.publish(&from_b).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let own = envelope::wrap(&Packet { address: [4u8; 32], body: b"from a".to_vec() }, t, DEFAULT_TTL_SECS).unwrap();
    a.publish(&own).await.unwrap();
    match timeout(Duration::from_secs(2), a.recv()).await.expect("событие B потерялось").unwrap() {
        Incoming::Event { event, .. } => assert_eq!(event.id, from_b.id),
        other => panic!("ожидалось событие B, пришло {other:?}"),
    }
}

#[tokio::test]
async fn spread_sends_each_event_to_one_relay() {
    let r1 = support::start().await;
    let r2 = support::start().await;
    let t = now();
    let mut bob = pool_on(&[&r1.url, &r2.url]).await;
    let a = envelope::wrap(&Packet { address: [1; 32], body: b"part-a".to_vec() }, t, DEFAULT_TTL_SECS).unwrap();
    let b = envelope::wrap(&Packet { address: [1; 32], body: b"part-b".to_vec() }, t, DEFAULT_TTL_SECS).unwrap();
    // Обе отправки в пути одновременно.
    let (sa, sb) = (bob.publish_spread(&a, 0), bob.publish_spread(&b, 1));
    let (ok_a, ok_b) = tokio::join!(sa, sb);
    assert!(ok_a && ok_b);
    // Каждое событие — ровно на одном релее, и на разных.
    assert_eq!(r1.store.lock().unwrap().len(), 1);
    assert_eq!(r2.store.lock().unwrap().len(), 1);
    assert_ne!(r1.store.lock().unwrap()[0].id, r2.store.lock().unwrap()[0].id);
}
