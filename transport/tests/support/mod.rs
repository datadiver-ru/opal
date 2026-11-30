//! Крошечный Nostr-релей для тестов: принимает EVENT, отвечает на REQ сохранёнными
//! событиями и EOSE, рассылает новые события живым подписчикам. Проверяет подписи.
//! Работает только на 127.0.0.1 и только пока идёт тест — никаких внешних серверов.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use nostr::prelude::*;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;

pub struct MockRelay {
    pub url: String,
    /// Что релей сохранил (не во всех тестах нужно).
    #[allow(dead_code)]
    pub store: Arc<Mutex<Vec<Event>>>,
}

#[allow(dead_code)]
pub async fn start() -> MockRelay {
    serve(TcpListener::bind("127.0.0.1:0").await.unwrap())
}

/// Релей на заданном порту — чтобы «поднять» его там, куда клиенты уже стучатся.
#[allow(dead_code)]
pub async fn start_at(port: u16) -> MockRelay {
    serve(TcpListener::bind(("127.0.0.1", port)).await.unwrap())
}

fn serve(listener: TcpListener) -> MockRelay {
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let store: Arc<Mutex<Vec<Event>>> = Arc::default();
    let (live, _) = broadcast::channel::<Event>(256);

    let store2 = store.clone();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let store = store2.clone();
            let live = live.clone();
            tokio::spawn(async move {
                let Ok(ws) = tokio_tungstenite::accept_async(tcp).await else { return };
                handle(ws, store, live).await;
            });
        }
    });
    MockRelay { url, store }
}

async fn handle(
    ws: tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    store: Arc<Mutex<Vec<Event>>>,
    live: broadcast::Sender<Event>,
) {
    let (mut tx, mut rx) = ws.split();
    let mut feed = live.subscribe();
    let mut subs: HashMap<SubscriptionId, Vec<Filter>> = HashMap::new();
    // Событие, опубликованное в момент подписки, попадает и в сохранённые, и в живой
    // поток. Настоящие релеи тоже так умеют, но тестовый не шлёт его по подписке дважды.
    let mut delivered: HashSet<(SubscriptionId, EventId)> = HashSet::new();
    let send = |m: RelayMessage<'static>| Message::Text(m.as_json().into());

    loop {
        tokio::select! {
            incoming = rx.next() => {
                let Some(Ok(Message::Text(text))) = incoming else { return };
                let Ok(msg) = ClientMessage::from_json(text.as_str()) else { continue };
                match msg {
                    ClientMessage::Event(ev) => {
                        let ev = ev.into_owned();
                        let ok = ev.verify().is_ok();
                        if ok {
                            store.lock().unwrap().push(ev.clone());
                            let _ = live.send(ev.clone());
                        }
                        let reply = RelayMessage::Ok { event_id: ev.id, status: ok, message: std::borrow::Cow::Borrowed(if ok { "" } else { "invalid: bad signature" }) };
                        if tx.send(send(reply)).await.is_err() { return }
                    }
                    ClientMessage::Req { subscription_id, filters } => {
                        let id = subscription_id.into_owned();
                        let filters: Vec<Filter> = filters.into_iter().map(|f| f.into_owned()).collect();
                        let stored: Vec<Event> = store.lock().unwrap().iter()
                            .filter(|e| filters.iter().any(|f| f.match_event(e, MatchEventOptions::new())))
                            .cloned().collect();
                        for e in stored {
                            delivered.insert((id.clone(), e.id));
                            if tx.send(send(RelayMessage::event(id.clone(), e))).await.is_err() { return }
                        }
                        if tx.send(send(RelayMessage::eose(id.clone()))).await.is_err() { return }
                        subs.insert(id, filters);
                    }
                    ClientMessage::Close(id) => { subs.remove(id.as_ref()); }
                    _ => {}
                }
            }
            ev = feed.recv() => {
                let Ok(ev) = ev else { continue };
                for (id, filters) in &subs {
                    if filters.iter().any(|f| f.match_event(&ev, MatchEventOptions::new()))
                        && delivered.insert((id.clone(), ev.id))
                        && tx.send(send(RelayMessage::event(id.clone(), ev.clone()))).await.is_err()
                    {
                        return;
                    }
                }
            }
        }
    }
}
