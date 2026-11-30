//! Проверка движка вживую: два движка — Алиса и Боб, у каждого свой Tor и своё
//! хранилище, как на двух устройствах — знакомятся и переписываются через
//! публичные релеи. Потом Алиса «закрывает приложение», Боб пишет, Алиса
//! открывает снова и получает пропущенное.
//!
//! **Публикует события на релеи** (около 7, срок хранения 1 час) — поэтому без
//! `--publish` не запускается.
//!
//!     cargo run -p opal-engine --example engine_tor -- --publish --pt target/pt [--route obfs4]
//!
//! `--route` — считать этот путь в Tor «сработавшим в прошлый раз» (как у
//! приложения, которое уже запускалось), иначе лестница начинается с прямого Tor.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use opal_engine::{ContactId, Delivery, Engine, EngineConfig, EngineEvent, NetStatus, NetworkMode};
use opal_store::{KdfParams, Store};
use opal_transport::{PluggableTransports, TorDirs};
use tokio::sync::broadcast::Receiver;
use tokio::time::timeout;

const DEVICE: [u8; 32] = [42; 32];
const STEP: Duration = Duration::from_secs(180);

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("✘ {msg}");
    std::process::exit(1);
}

struct Args {
    publish: bool,
    pt: Option<PathBuf>,
    route: Option<String>,
}

fn args() -> Args {
    let mut a = Args { publish: false, pt: None, route: None };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--publish" => a.publish = true,
            "--pt" => a.pt = it.next().map(PathBuf::from),
            "--route" => a.route = it.next(),
            other => fail(format!("непонятный аргумент: {other}")),
        }
    }
    a
}

fn config(base: &Path, who: &str, pt: &Option<PathBuf>) -> EngineConfig {
    let transports = pt.as_ref().map(|d| PluggableTransports::from_bundle(d).unwrap_or_else(|e| fail(format!("комплект мостов: {e}"))));
    let mut c = EngineConfig::new(NetworkMode::Tor { dirs: TorDirs::under(&base.join(format!("tor-{who}"))), transports });
    c.event_ttl = Duration::from_secs(3600);
    c
}

fn store(path: &Path, route: &Option<String>) -> Store {
    let s = if Store::exists(path) {
        Store::open(path, &DEVICE, None)
    } else {
        Store::create(path, &DEVICE, None, KdfParams::DEFAULT)
    }
    .unwrap_or_else(|e| fail(e));
    if let Some(r) = route {
        s.set_setting("tor_route", r.as_bytes()).unwrap_or_else(|e| fail(e));
    }
    s
}

/// Ждёт событие, печатая по дороге состояние сети и релеев.
async fn wait<T>(who: &str, rx: &mut Receiver<EngineEvent>, what: &str, mut pick: impl FnMut(&EngineEvent) -> Option<T>) -> T {
    let r = timeout(STEP, async {
        loop {
            let Ok(e) = rx.recv().await else { continue };
            match &e {
                EngineEvent::Network(NetStatus::Trying(r)) => println!("   … {who}: Tor пробует {r}"),
                EngineEvent::Network(NetStatus::Online(r)) => println!("   ✔ {who}: в сети ({r})"),
                EngineEvent::Network(NetStatus::Offline(why)) => println!("   ⚠ {who}: Tor не запустился: {why}"),
                EngineEvent::Relay { relay, connected, .. } => {
                    println!("   {} {who} ↔ {relay}", if *connected { "✔" } else { "✘" })
                }
                _ => {}
            }
            if let Some(v) = pick(&e) {
                return v;
            }
        }
    })
    .await;
    r.unwrap_or_else(|_| fail(format!("{who}: не дождались «{what}» за {} с", STEP.as_secs())))
}

async fn online(who: &str, engine: &Engine, rx: &mut Receiver<EngineEvent>) {
    if matches!(engine.status(), NetStatus::Online(_)) {
        return;
    }
    wait(who, rx, "сеть", |e| matches!(e, EngineEvent::Network(NetStatus::Online(_))).then_some(())).await;
}

async fn received(who: &str, rx: &mut Receiver<EngineEvent>, text: &str) {
    wait(who, rx, text, |e| match e {
        EngineEvent::Message(m) if !m.outgoing && m.text == text => Some(()),
        _ => None,
    })
    .await;
}

async fn sent(who: &str, rx: &mut Receiver<EngineEvent>, seq: i64) {
    wait(who, rx, "доставка на релей", |e| match e {
        EngineEvent::Delivery { seq: s, state: Delivery::Sent, .. } if *s == seq => Some(()),
        _ => None,
    })
    .await;
}

/// Сообщение от одного движка другому, с замером времени.
async fn say(
    (from, engine, rx): (&str, &Engine, &mut Receiver<EngineEvent>),
    to_contact: ContactId,
    (to, to_rx): (&str, &mut Receiver<EngineEvent>),
    text: &str,
) -> Duration {
    // `to` — в родительном падеже («у Боба»), для журнала — именительный.
    let to_who = if to == "Боба" { "Боб" } else { "Алиса" };
    let t = Instant::now();
    let m = engine.send(to_contact, text).await.unwrap_or_else(|e| fail(e));
    println!("{from}: «{text}»");
    sent(from, rx, m.seq).await;
    received(to_who, to_rx, text).await;
    let took = t.elapsed();
    println!("   ✔ у {to} через {:.1} с", took.as_secs_f64());
    took
}

#[tokio::main]
async fn main() {
    let a = args();
    if !a.publish {
        eprintln!("Демо опубликует на wss://relay.primal.net и wss://nos.lol около 7 зашифрованных событий kind 1059 со сроком хранения 1 час.");
        eprintln!("Если согласны — добавьте флаг --publish.");
        std::process::exit(2);
    }
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/engine-demo");
    // Каждый прогон — с чистого листа (Tor-каталоги оставляем: это кэш сети, не данные).
    for f in ["alice.db", "bob.db"] {
        let _ = std::fs::remove_file(base.join(f));
    }
    std::fs::create_dir_all(&base).unwrap_or_else(|e| fail(e));
    let (a_db, b_db) = (base.join("alice.db"), base.join("bob.db"));
    let total = Instant::now();

    println!("1. Запуск двух движков (у каждого свой Tor)");
    let alice = Engine::start(store(&a_db, &a.route), config(&base, "alice", &a.pt)).await.unwrap_or_else(|e| fail(e));
    let bob = Engine::start(store(&b_db, &a.route), config(&base, "bob", &a.pt)).await.unwrap_or_else(|e| fail(e));
    let (mut a_rx, mut b_rx) = (alice.subscribe(), bob.subscribe());
    let t = Instant::now();
    online("Алиса", &alice, &mut a_rx).await;
    online("Боб", &bob, &mut b_rx).await;
    println!("   оба в сети за {:.1} с", t.elapsed().as_secs_f64());

    println!("\n2. Алиса приглашает, Боб отвечает");
    let invite = alice.create_invite("Боб").unwrap_or_else(|e| fail(e));
    let t = Instant::now();
    let alice_at_bob = bob.accept_invite(&invite.link, "Алиса", "Привет! Это Боб, через движок и Tor").unwrap_or_else(|e| fail(e));
    let bob_at_alice = wait("Алиса", &mut a_rx, "ответ на приглашение", |e| match e {
        EngineEvent::ContactAdded { contact } => Some(*contact),
        _ => None,
    })
    .await;
    println!("   ✔ у Алисы новый контакт через {:.1} с", t.elapsed().as_secs_f64());
    let codes = (alice.contacts().unwrap()[0].safety_code.clone(), bob.contacts().unwrap()[0].safety_code.clone());
    println!("   код безопасности: {} …  совпадает у обоих: {}", &codes.0[..17], if codes.0 == codes.1 { "да ✔" } else { "НЕТ ✘" });

    println!("\n3. Переписка");
    let mut times = Vec::new();
    for i in 1..=2 {
        times.push(say(("Алиса", &alice, &mut a_rx), bob_at_alice, ("Боба", &mut b_rx), &format!("Сообщение {i} от Алисы")).await);
        times.push(say(("Боб", &bob, &mut b_rx), alice_at_bob, ("Алисы", &mut a_rx), &format!("Ответ {i} от Боба")).await);
    }

    println!("\n4. Алиса закрывает приложение, Боб пишет, Алиса открывает снова");
    drop(alice.shutdown().await.unwrap_or_else(|e| fail(e)));
    let m = bob.send(alice_at_bob, "Это пока тебя не было").await.unwrap_or_else(|e| fail(e));
    sent("Боб", &mut b_rx, m.seq).await;
    println!("   ✔ у Боба отправлено, Алиса офлайн");
    let t = Instant::now();
    let alice = Engine::start(store(&a_db, &None), config(&base, "alice", &a.pt)).await.unwrap_or_else(|e| fail(e));
    let mut a_rx = alice.subscribe();
    received("Алиса", &mut a_rx, "Это пока тебя не было").await;
    println!("   ✔ Алиса после перезапуска получила пропущенное через {:.1} с (вместе с запуском Tor)", t.elapsed().as_secs_f64());
    times.push(say(("Алиса", &alice, &mut a_rx), bob_at_alice, ("Боба", &mut b_rx), "Я вернулась, сессия жива").await);

    let history = alice.messages(bob_at_alice, None, 100).unwrap_or_else(|e| fail(e));
    let dupes = history.len() != {
        let mut t: Vec<_> = history.iter().map(|m| m.text.clone()).collect();
        t.dedup();
        t.len()
    };
    times.sort();
    println!("\nИтог за {:.0} с:", total.elapsed().as_secs_f64());
    println!("   • сообщений в переписке у Алисы: {} (дублей: {})", history.len(), if dupes { "есть ✘" } else { "нет ✔" });
    println!("   • доставка: медиана {:.1} с, худшая {:.1} с", times[times.len() / 2].as_secs_f64(), times[times.len() - 1].as_secs_f64());
    println!("   • все исходящие доставлены: {}", if history.iter().filter(|m| m.outgoing).all(|m| m.state == Delivery::Sent) { "да ✔" } else { "нет ✘" });
    drop(alice.shutdown().await);
    drop(bob.shutdown().await);
}
