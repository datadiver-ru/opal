//! Тестовый Nostr-релей на 127.0.0.1 — чтобы гонять приложение (отладочную сборку)
//! без Tor и без публичных релеев: ничего не уходит в интернет.
//!
//!     cargo run -p opal-ffi --example mock_relay -- [порт, по умолчанию 7777]
//!
//! Затем две копии приложения со своими данными:
//!
//!     $env:OPAL_TEST_RELAY='ws://127.0.0.1:7777'; $env:OPAL_DATA_DIR='…\alice'; .\opal.exe

#[path = "../../transport/tests/support/mod.rs"]
mod support;

#[tokio::main]
async fn main() {
    let port = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(7777);
    let relay = support::start_at(port).await;
    println!("тестовый релей: {}", relay.url);
    let _ = tokio::signal::ctrl_c().await;
}
