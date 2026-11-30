//! Проверка Tor вживую, только чтение: ничего не публикует.
//!
//! Запускает встроенный Tor (по лестнице: напрямую, затем мосты), подключается к
//! каждому релею из аргументов в своей изолированной цепочке и подписывается на
//! случайный (пустой) адрес — релей должен ответить EOSE.
//!
//!     cargo run -p opal-transport --example tor_check -- [--pt <комплект>] [--only <путь>] wss://nos.lol ...
//!
//! `--pt` — распакованный Tor Expert Bundle (программы мостов и встроенные мосты);
//! `--only direct|obfs4|webtunnel|snowflake|meek` — проверить одну ступень;
//! `--bridges <файл>` — свои мосты (по строке на мост), пробуются раньше встроенных.
//! Подробности работы Tor: переменная RUST_LOG=info.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nostr::prelude::SubscriptionId;
use opal_transport::{envelope, BridgeKind, Circuit, Incoming, PluggableTransports, Route, Tor, TorDirs, TorOptions};
use rand_core::{OsRng, RngCore};
use tokio::time::timeout;

fn parse_route(s: &str) -> Route {
    match s {
        "direct" => Route::Direct,
        "obfs4" => Route::Bridge(BridgeKind::Obfs4),
        "webtunnel" => Route::Bridge(BridgeKind::WebTunnel),
        "snowflake" => Route::Bridge(BridgeKind::Snowflake),
        "meek" => Route::Bridge(BridgeKind::Meek),
        other => {
            eprintln!("неизвестный путь: {other}");
            std::process::exit(2);
        }
    }
}

#[tokio::main]
async fn main() {
    if std::env::var_os("RUST_LOG").is_some() {
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_ansi(false)
            .init();
    }

    let mut args = std::env::args().skip(1);
    let mut pt_dir = None;
    let mut only = None;
    let mut own: Option<PathBuf> = None;
    let mut relays = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--pt" => pt_dir = args.next().map(PathBuf::from),
            "--only" => only = args.next().map(|s| parse_route(&s)),
            "--bridges" => own = args.next().map(PathBuf::from),
            _ => relays.push(a),
        }
    }
    if relays.is_empty() {
        eprintln!("укажите релеи: tor_check [--pt DIR] [--only ROUTE] wss://nos.lol ...");
        std::process::exit(2);
    }

    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/arti-dev");
    let mut options = TorOptions::new(TorDirs::under(&base));
    if let Some(dir) = &pt_dir {
        match PluggableTransports::from_bundle(dir) {
            Ok(mut pts) => {
                if let Some(file) = &own {
                    let text = std::fs::read_to_string(file).expect("файл мостов");
                    if let Err(e) = pts.prepend_bridges(text.lines()) {
                        eprintln!("✘ свои мосты: {e}");
                        std::process::exit(1);
                    }
                }
                if let Some(Route::Bridge(kind)) = only {
                    // Оставляем только нужный тип, чтобы лестница не ушла дальше.
                    pts.retain_only(kind);
                    if !pts.available().contains(&kind) {
                        eprintln!("✘ нет годных мостов {}", kind.name());
                        std::process::exit(1);
                    }
                }
                for kind in BridgeKind::LADDER {
                    println!("  мосты {}: {}", kind.name(), pts.bridges(kind).len());
                }
                options.transports = Some(pts);
            }
            Err(e) => {
                eprintln!("✘ комплект мостов: {e}");
                std::process::exit(1);
            }
        }
    }
    options.last_good = only;
    if only.is_some() {
        options.stage_timeout = Duration::from_secs(180);
    }

    let started = Instant::now();
    let stage_start = std::cell::Cell::new(Instant::now());
    let tor = Tor::start_with(options, |route| {
        stage_start.set(Instant::now());
        println!("… пробую: {route}");
    })
    .await;
    let tor = match tor {
        Ok(t) => t,
        Err(e) => {
            eprintln!("✘ Tor не запустился: {e}");
            std::process::exit(1);
        }
    };
    if only.is_some_and(|r| r != tor.route()) {
        eprintln!("✘ подключился не тем путём: {}", tor.route());
        std::process::exit(1);
    }
    println!(
        "✔ Tor подключён: {} (ступень {:.1} с, всего {:.1} с)",
        tor.route(),
        stage_start.get().elapsed().as_secs_f64(),
        started.elapsed().as_secs_f64()
    );

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let mut ok = 0;
    for url in &relays {
        let circuit = Circuit::new();
        let t = Instant::now();
        let mut conn = match tor.connect_relay(url, &circuit).await {
            Ok(c) => c,
            Err(e) => {
                println!("✘ {url}: {e}");
                continue;
            }
        };
        let connected = t.elapsed();
        let mut addr = [0u8; 32];
        OsRng.fill_bytes(&mut addr);
        let sub = SubscriptionId::generate();
        if let Err(e) = conn.subscribe(&sub, envelope::filter_for(&[addr], now)).await {
            println!("✘ {url}: подписка: {e}");
            continue;
        }
        let eose = timeout(Duration::from_secs(30), async {
            loop {
                match conn.recv().await {
                    Ok(Incoming::EndOfStored(id)) if id == sub => return Ok(()),
                    Ok(Incoming::Closed { reason, .. }) => return Err(reason),
                    Ok(_) => continue,
                    Err(e) => return Err(e.to_string()),
                }
            }
        })
        .await;
        match eose {
            Ok(Ok(())) => {
                ok += 1;
                println!("✔ {url}: соединение {:.2} с, EOSE через {:.2} с", connected.as_secs_f64(), t.elapsed().as_secs_f64());
            }
            Ok(Err(reason)) => println!("✘ {url}: {reason}"),
            Err(_) => println!("✘ {url}: нет EOSE за 30 с"),
        }
        let _ = conn.unsubscribe(&sub).await;
        conn.close().await;
    }
    println!("итог: {ok}/{} релеев через Tor ({})", relays.len(), tor.route());
}
