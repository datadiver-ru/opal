//! Демо: два клиента Опала — Алиса и Боб — знакомятся по приглашению и
//! переписываются через Tor и настоящие Nostr-релеи.
//!
//! Это проверка всей идеи целиком: приглашение → первое сообщение → Olm-переписка,
//! каждый пакет — обычное событие kind 1059 с одноразовым автором, каждый клиент —
//! в своей цепочке Tor (у Алисы и Боба разные выходные узлы, как у разных устройств).
//!
//! **Публикует события на релеи** — поэтому без флага `--publish` не запускается.
//! События зашифрованы, подписаны одноразовыми ключами и помечены сроком
//! хранения (`--ttl`, по умолчанию час): честный релей удалит их сам.
//!
//!     cargo run -p opal-transport --example tor_chat -- --publish [--pt <комплект>] [--only <путь>] [--rounds N] [--ttl СЕК] wss://relay.primal.net ...
//!     cargo run -p opal-transport --example tor_chat -- --local
//!
//! `--local` — без сети и без Tor: тестовый релей прямо в процессе (проверка логики).

#[path = "../tests/support/mod.rs"]
mod support;

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use nostr::prelude::*;
use opal_core::{Conversation, Identity, Invite, Packet};
use opal_transport::envelope;
use opal_transport::{
    BridgeKind, Circuit, PluggableTransports, PoolMessage, RelayConnection, RelayPool, Route, Tor, TorDirs, TorOptions,
};
use tokio::time::timeout;

/// Сколько ждать доставки одного сообщения.
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(120);
/// Сколько ждать, пока релеи подтвердят подписку.
const EOSE_TIMEOUT: Duration = Duration::from_secs(45);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn short(bytes: &[u8]) -> String {
    bytes.iter().take(4).map(|b| format!("{b:02x}")).collect::<String>() + "…"
}

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("✘ {msg}");
    std::process::exit(1);
}

fn parse_route(s: &str) -> Route {
    match s {
        "direct" => Route::Direct,
        "obfs4" => Route::Bridge(BridgeKind::Obfs4),
        "webtunnel" => Route::Bridge(BridgeKind::WebTunnel),
        "snowflake" => Route::Bridge(BridgeKind::Snowflake),
        "meek" => Route::Bridge(BridgeKind::Meek),
        other => fail(format!("неизвестный путь: {other}")),
    }
}

struct Args {
    publish: bool,
    local: bool,
    pt_dir: Option<PathBuf>,
    only: Option<Route>,
    rounds: usize,
    ttl: u64,
    relays: Vec<String>,
}

fn parse_args() -> Args {
    let mut a = Args { publish: false, local: false, pt_dir: None, only: None, rounds: 2, ttl: 3600, relays: Vec::new() };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--publish" => a.publish = true,
            "--local" => a.local = true,
            "--pt" => a.pt_dir = it.next().map(PathBuf::from),
            "--only" => a.only = it.next().map(|s| parse_route(&s)),
            "--rounds" => a.rounds = it.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| fail("--rounds: нужно число")),
            "--ttl" => a.ttl = it.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| fail("--ttl: нужно число секунд")),
            _ => a.relays.push(arg),
        }
    }
    a
}

/// Как клиенты выходят в сеть.
enum Net {
    /// Тестовый релей в процессе, напрямую (`--local`).
    Local,
    Tor(Tor),
}

async fn start_tor(args: &Args) -> Tor {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/arti-dev");
    let mut options = TorOptions::new(TorDirs::under(&base));
    if let Some(dir) = &args.pt_dir {
        let mut pts = PluggableTransports::from_bundle(dir).unwrap_or_else(|e| fail(format!("комплект мостов: {e}")));
        if let Some(Route::Bridge(kind)) = args.only {
            pts.retain_only(kind);
        }
        options.transports = Some(pts);
    }
    options.last_good = args.only;
    let started = Instant::now();
    let tor = Tor::start_with(options, |route| println!("   … Tor: пробую {route}"))
        .await
        .unwrap_or_else(|e| fail(format!("Tor не запустился: {e}")));
    println!("   ✔ Tor подключён: {} за {:.1} с", tor.route(), started.elapsed().as_secs_f64());
    tor
}

/// Клиент подключается ко всем релеям сразу, каждый — в своей цепочке Tor.
async fn connect(name: &str, net: &Net, relays: &[String]) -> RelayPool {
    let mut pool = RelayPool::new();
    match net {
        Net::Local => {
            for url in relays {
                pool.add(RelayConnection::connect_direct(url).await.unwrap_or_else(|e| fail(e)));
            }
        }
        Net::Tor(tor) => {
            // Одна цепочка на контакт: у Алисы и Боба разные, как у разных людей.
            let circuit = Circuit::new();
            let attempts = relays.iter().map(|url| {
                let tor = tor.clone();
                let circuit = circuit.clone();
                async move {
                    let t = Instant::now();
                    (url.clone(), tor.connect_relay(url, &circuit).await, t.elapsed())
                }
            });
            for (url, result, took) in join_all(attempts).await {
                match result {
                    Ok(conn) => {
                        println!("   ✔ {name} → {url}: {:.1} с", took.as_secs_f64());
                        pool.add(conn);
                    }
                    Err(e) => println!("   ✘ {name} → {url}: {e}"),
                }
            }
        }
    }
    if pool.is_empty() {
        fail(format!("{name}: ни один релей недоступен"));
    }
    pool
}

/// Ждёт, пока все релеи пула подтвердят подписку (EOSE): дальше события придут вживую.
async fn wait_eose(name: &str, pool: &mut RelayPool, sub: &SubscriptionId) {
    let mut pending: HashSet<String> = pool.relays().into_iter().collect();
    let res = timeout(EOSE_TIMEOUT, async {
        while !pending.is_empty() {
            match pool.next().await {
                Some(PoolMessage::EndOfStored { relay, subscription }) if &subscription == sub => {
                    pending.remove(&relay);
                }
                Some(PoolMessage::Closed { relay, reason, .. }) => {
                    println!("   ⚠ {name}: {relay} закрыл подписку: {reason}");
                    pending.remove(&relay);
                }
                Some(PoolMessage::Disconnected { relay }) => {
                    println!("   ⚠ {name}: {relay} отключился");
                    pending.remove(&relay);
                }
                Some(_) => {}
                None => fail(format!("{name}: все релеи отключились")),
            }
        }
    })
    .await;
    if res.is_err() {
        println!("   ⚠ {name}: нет подтверждения подписки от {pending:?}, продолжаю");
    }
}

/// Ждёт пакет на одном из адресов. Возвращает тело пакета и релей, с которого он пришёл.
async fn receive(name: &str, pool: &mut RelayPool, addresses: &[[u8; 32]; 3]) -> (Vec<u8>, String) {
    let res = timeout(DELIVERY_TIMEOUT, async {
        loop {
            match pool.next().await {
                Some(PoolMessage::Event { relay, event, .. }) => {
                    if let Some(body) = addresses.iter().find_map(|a| envelope::unwrap(&event, a).ok()) {
                        return (body, relay);
                    }
                }
                Some(PoolMessage::Closed { relay, reason, .. }) => println!("   ⚠ {name}: {relay} закрыл подписку: {reason}"),
                Some(PoolMessage::Notice { relay, message }) => println!("   · {name}: {relay}: {message}"),
                Some(PoolMessage::Disconnected { relay }) => println!("   ⚠ {name}: {relay} отключился"),
                Some(PoolMessage::EndOfStored { .. }) => {}
                None => fail(format!("{name}: все релеи отключились")),
            }
        }
    })
    .await;
    res.unwrap_or_else(|_| fail(format!("{name}: сообщение не пришло за {} с", DELIVERY_TIMEOUT.as_secs())))
}

/// Что увидит релей: всё, что о событии можно узнать снаружи.
struct Seen {
    authors: HashSet<PublicKey>,
    recipients: HashSet<PublicKey>,
    sizes: HashSet<usize>,
    events: Vec<Event>,
}

impl Seen {
    fn note(&mut self, event: &Event) {
        self.authors.insert(event.pubkey);
        self.recipients.extend(event.tags.public_keys());
        self.sizes.insert(event.content.len());
        self.events.push(event.clone());
    }
}

/// Отправка пакета на все релеи отправителя.
async fn send(name: &str, pool: &mut RelayPool, packet: &Packet, ttl: u64, seen: &mut Seen) -> Instant {
    let event = envelope::wrap(packet, now(), ttl).unwrap_or_else(|e| fail(e));
    seen.note(&event);
    let sent = Instant::now();
    let report = pool.publish(&event).await;
    for (url, e) in &report.failed {
        println!("   ⚠ {name} → {url}: {e}");
    }
    if !report.delivered() {
        fail(format!("{name}: ни один релей не принял событие"));
    }
    println!(
        "   → событие {}: автор {} (одноразовый), получатель {}, {} байт, принято {}/{} релеями",
        short(event.id.as_bytes()),
        short(&event.pubkey.to_bytes()),
        short(&envelope::address_pubkey(&packet.address).to_bytes()),
        event.content.len(),
        report.accepted.len(),
        report.accepted.len() + report.failed.len(),
    );
    sent
}

/// Один ход переписки: `from` пишет, `to` получает. Возвращает время доставки.
async fn exchange(
    (from_name, from_conv, from_pool): (&str, &mut Conversation, &mut RelayPool),
    (to_name, to_conv, to_pool): (&str, &mut Conversation, &mut RelayPool),
    text: &str,
    ttl: u64,
    seen: &mut Seen,
) -> Duration {
    println!("{from_name}: «{text}»");
    let packet = from_conv.encrypt(text.as_bytes(), now()).unwrap_or_else(|e| fail(e));
    let sent = send(from_name, from_pool, &packet, ttl, seen).await;
    let (body, relay) = receive(to_name, to_pool, &to_conv.listening_addresses(now())).await;
    let took = sent.elapsed();
    let plain = to_conv.decrypt(&body).unwrap_or_else(|e| fail(format!("{to_name}: {e}")));
    let plain = String::from_utf8_lossy(&plain);
    if plain != text {
        fail(format!("{to_name} получил не то: «{plain}»"));
    }
    println!("   ✔ у получателя ({to_name}) через {:.1} с, пришло с {relay}", took.as_secs_f64());
    took
}

#[tokio::main]
async fn main() {
    if std::env::var_os("RUST_LOG").is_some() {
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_ansi(false)
            .init();
    }
    let args = parse_args();

    // Адреса релеев: к чему подключаться и что положить в приглашение.
    let (net, connect_to, invite_relays, local_relay) = if args.local {
        let relay = support::start().await;
        // Ядро пускает в приглашение только wss:// (и ws:// для .onion), а тестовый
        // релей — ws://127.0.0.1, поэтому в приглашении — заглушка.
        let url = relay.url.clone();
        (Net::Local, vec![url], vec!["wss://relay.invalid".to_string()], Some(relay))
    } else {
        if args.relays.is_empty() {
            fail("укажите релеи: tor_chat --publish wss://relay.primal.net ...");
        }
        if !args.publish {
            eprintln!(
                "Демо опубликует на {} примерно {} зашифрованных событий kind 1059 со сроком хранения {} с.",
                args.relays.join(", "),
                1 + 2 * args.rounds,
                args.ttl
            );
            eprintln!("Если согласны — добавьте флаг --publish. Проверка без сети: --local.");
            std::process::exit(2);
        }
        println!("Запускаю Tor…");
        let tor = start_tor(&args).await;
        (Net::Tor(tor), args.relays.clone(), args.relays.clone(), None)
    };

    let mut seen = Seen { authors: HashSet::new(), recipients: HashSet::new(), sizes: HashSet::new(), events: Vec::new() };
    let total = Instant::now();

    // --- 1. Алиса создаёт приглашение и слушает адреса первого сообщения.
    println!("\n1. Алиса создаёт приглашение и подключается к релеям");
    let mut alice = Identity::generate();
    let (invite, pending) = alice
        .create_invite(invite_relays.clone(), now(), 600)
        .unwrap_or_else(|e| fail(e));
    let link = invite.to_link().unwrap_or_else(|e| fail(e));
    println!("   приглашение: {}… ({} символов, действует 10 минут)", &link[..24], link.len());
    let mut a_pool = connect("Алиса", &net, &connect_to).await;
    let a_invite_sub = SubscriptionId::generate();
    a_pool.subscribe(&a_invite_sub, envelope::filter_for(&pending.listening_addresses(now()), now())).await;
    wait_eose("Алиса", &mut a_pool, &a_invite_sub).await;

    // --- 2. Боб «сканирует QR», подключается сам и пишет первое сообщение.
    println!("\n2. Боб принимает приглашение и пишет первым");
    let bob = Identity::generate();
    let scanned = Invite::parse(&link).unwrap_or_else(|e| fail(e));
    let mut b_pool = connect("Боб", &net, &connect_to).await;
    let first_text = "Привет! Это Боб, пишу через Tor";
    let (mut b_conv, first) = bob.accept_invite(&scanned, first_text.as_bytes(), now()).unwrap_or_else(|e| fail(e));
    println!("Боб: «{first_text}»");
    let sent = send("Боб", &mut b_pool, &first, args.ttl, &mut seen).await;

    // --- 3. Алиса получает первое сообщение и завершает установку сессии.
    let (body, relay) = receive("Алиса", &mut a_pool, &pending.listening_addresses(now())).await;
    let first_took = sent.elapsed();
    let (mut a_conv, text) = alice.complete_invite(&pending, &body, now()).unwrap_or_else(|e| fail(e));
    if text != first_text.as_bytes() {
        fail("Алиса получила не то первое сообщение");
    }
    println!("   ✔ у Алисы через {:.1} с, пришло с {relay}; сессия Olm установлена", first_took.as_secs_f64());
    if a_conv.peer_identity() != bob.identity_key() {
        fail("ключ личности собеседника не совпал");
    }

    // --- 4. Оба переходят на адреса пары (их нет в приглашении).
    println!("\n3. Переписка на новых адресах пары");
    a_pool.unsubscribe(&a_invite_sub).await;
    let a_sub = SubscriptionId::generate();
    a_pool.subscribe(&a_sub, envelope::filter_for(&a_conv.listening_addresses(now()), now())).await;
    let b_sub = SubscriptionId::generate();
    b_pool.subscribe(&b_sub, envelope::filter_for(&b_conv.listening_addresses(now()), now())).await;
    wait_eose("Алиса", &mut a_pool, &a_sub).await;
    wait_eose("Боб", &mut b_pool, &b_sub).await;

    let mut times = vec![first_took];
    for i in 1..=args.rounds {
        let t = exchange(
            ("Алиса", &mut a_conv, &mut a_pool),
            ("Боб", &mut b_conv, &mut b_pool),
            &format!("Привет, Боб! Сообщение {i}, всё зашифровано"),
            args.ttl,
            &mut seen,
        )
        .await;
        times.push(t);
        let t = exchange(
            ("Боб", &mut b_conv, &mut b_pool),
            ("Алиса", &mut a_conv, &mut a_pool),
            &format!("Получил! Ответ {i}"),
            args.ttl,
            &mut seen,
        )
        .await;
        times.push(t);
    }

    // --- 5. Что видел релей.
    let n = seen.events.len();
    let a_id = alice.identity_key();
    let b_id = bob.identity_key();
    let leaked = seen.events.iter().any(|e| {
        let json = e.as_json();
        [a_id, b_id].iter().any(|k| json.contains(&opal_core::address::to_hex(k)))
    });
    times.sort();
    println!("\nИтог: {n} сообщений доставлено за {:.1} с", total.elapsed().as_secs_f64());
    println!(
        "   доставка: медиана {:.1} с, худшая {:.1} с",
        times[times.len() / 2].as_secs_f64(),
        times[times.len() - 1].as_secs_f64()
    );
    println!("Что видел релей:");
    println!("   • {n} событий kind 1059 — как обычные личные сообщения Nostr");
    println!("   • {} разных авторов на {n} событий (каждый ключ — одноразовый)", seen.authors.len());
    println!("   • адресов получателя: {} — адрес из приглашения и по одному на каждое направление пары", seen.recipients.len());
    println!("   • размеры содержимого: {:?} байт — длина текста не видна", seen.sizes);
    println!("   • ключи личности Алисы и Боба в событиях: {}", if leaked { "НАЙДЕНЫ ✘" } else { "нет ✔" });
    if let Some(relay) = &local_relay {
        let stored = relay.store.lock().unwrap();
        let ids: HashSet<EventId> = seen.events.iter().map(|e| e.id).collect();
        println!(
            "   • тестовый релей хранит {} событий, все они — наши конверты: {}",
            stored.len(),
            if stored.iter().all(|e| ids.contains(&e.id)) { "да ✔" } else { "нет ✘" }
        );
    }
    if let Net::Tor(tor) = &net {
        println!("   • IP Алисы и Боба релей не видел: оба шли через Tor ({}), в разных цепочках", tor.route());
    }
    if leaked || seen.authors.len() != n {
        std::process::exit(1);
    }
}
