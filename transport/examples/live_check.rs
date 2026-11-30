//! Проверка на живых публичных релеях: приглашение → первое сообщение → ответ.
//!
//! ВНИМАНИЕ: подключение прямое, без Tor — релей видит IP этого компьютера.
//! Только для разработки. Пакеты — зашифрованный шум со сроком жизни 3 часа.
//!
//! Запуск: cargo run -p opal-transport --example live_check -- wss://relay.one wss://relay.two

use std::time::{Duration, Instant};

use nostr::prelude::*;
use opal_core::{Identity, Invite};
use opal_transport::envelope;
use opal_transport::{Incoming, RelayConnection};
use tokio::time::timeout;

const TTL: u64 = 3 * 60 * 60;
const WAIT: Duration = Duration::from_secs(20);

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

async fn wait_event<S>(conn: &mut RelayConnection<S>, addrs: &[[u8; 32]]) -> Result<Vec<u8>, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    timeout(WAIT, async {
        loop {
            match conn.recv().await.map_err(|e| e.to_string())? {
                Incoming::Event { event, .. } => {
                    if let Some(body) = addrs.iter().find_map(|a| envelope::unwrap(&event, a).ok()) {
                        return Ok(body);
                    }
                }
                Incoming::Closed { reason, .. } => return Err(format!("подписка закрыта релеем: {reason}")),
                Incoming::Notice(n) => eprintln!("    NOTICE: {n}"),
                _ => {}
            }
        }
    })
    .await
    .map_err(|_| "событие не пришло за 20 с".to_string())?
}

async fn check(url: &str) -> Result<String, String> {
    let t = now();
    let started = Instant::now();

    let mut alice = Identity::generate();
    let (invite, pending) = alice.create_invite(vec![url.to_string()], t, 3600).map_err(|e| e.to_string())?;
    let mut a = RelayConnection::connect_direct(url).await.map_err(|e| e.to_string())?;
    let mut b = RelayConnection::connect_direct(url).await.map_err(|e| e.to_string())?;
    let connect_ms = started.elapsed().as_millis();

    a.subscribe(&SubscriptionId::new("i"), envelope::filter_for(&pending.listening_addresses(t), t))
        .await
        .map_err(|e| e.to_string())?;

    // B принимает приглашение и отправляет первое сообщение.
    let bob = Identity::generate();
    let (mut b_conv, first) = bob
        .accept_invite(&Invite::parse(&invite.to_text().unwrap()).unwrap(), b"live check", t)
        .map_err(|e| e.to_string())?;
    let sent = Instant::now();
    b.publish(&envelope::wrap(&first, t, TTL).unwrap()).await.map_err(|e| format!("первое сообщение: {e}"))?;
    let body = wait_event(&mut a, &pending.listening_addresses(t)).await?;
    let first_ms = sent.elapsed().as_millis();
    let (mut a_conv, text) = alice.complete_invite(&pending, &body, t).map_err(|e| e.to_string())?;
    if text != b"live check" {
        return Err("текст первого сообщения не совпал".into());
    }

    // A отвечает на адрес пары.
    b.subscribe(&SubscriptionId::new("p"), envelope::filter_for(&b_conv.listening_addresses(t), t))
        .await
        .map_err(|e| e.to_string())?;
    let reply = a_conv.encrypt(b"reply ok", t).map_err(|e| e.to_string())?;
    let sent = Instant::now();
    a.publish(&envelope::wrap(&reply, t, TTL).unwrap()).await.map_err(|e| format!("ответ: {e}"))?;
    let body = wait_event(&mut b, &b_conv.listening_addresses(t)).await?;
    let reply_ms = sent.elapsed().as_millis();
    if b_conv.decrypt(&body).map_err(|e| e.to_string())? != b"reply ok" {
        return Err("текст ответа не совпал".into());
    }

    a.close().await;
    b.close().await;
    Ok(format!("подключение {connect_ms} мс, первое сообщение {first_ms} мс, ответ {reply_ms} мс"))
}

#[tokio::main]
async fn main() {
    let relays: Vec<String> = std::env::args().skip(1).collect();
    if relays.is_empty() {
        eprintln!("укажите адреса релеев: wss://...");
        std::process::exit(2);
    }
    let mut ok = 0;
    for url in &relays {
        println!("{url}");
        match check(url).await {
            Ok(stats) => {
                ok += 1;
                println!("  ✔ работает: {stats}");
            }
            Err(e) => println!("  ✘ {e}"),
        }
    }
    println!("итого: {ok} из {}", relays.len());
}
