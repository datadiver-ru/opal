//! C-интерфейс так, как его видит приложение: только строки JSON и хэндлы.
//! Два «приложения» на тестовом релее — без Tor и без внешней сети.

#[path = "../../transport/tests/support/mod.rs"]
mod support;

use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use opal_ffi::{opal_call, opal_close, opal_free, opal_next_event, opal_open, opal_store_state};
use serde_json::{json, Value};

const KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";

struct TempDb(PathBuf);

impl TempDb {
    fn new(name: &str) -> Self {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!("opal-ffi-{name}-{}-{n}.db", std::process::id())))
    }
    fn path(&self) -> &str {
        self.0.to_str().unwrap()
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

fn take(p: *mut c_char) -> Option<Value> {
    if p.is_null() {
        return None;
    }
    // SAFETY: строка от Опала, освобождаем ровно один раз.
    let v = serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
    unsafe { opal_free(p) };
    Some(v)
}

fn state(path: &str) -> i32 {
    let c = CString::new(path).unwrap();
    // SAFETY: корректная C-строка.
    unsafe { opal_store_state(c.as_ptr()) }
}

fn open(db: &TempDb, relay: &str, pin: Option<&str>, create: bool) -> Value {
    let cfg = json!({
        "store_path": db.path(), "device_key": KEY, "pin": pin, "create": create,
        "direct": true, "connect_override": relay,
    });
    let c = CString::new(cfg.to_string()).unwrap();
    // SAFETY: корректная C-строка.
    take(unsafe { opal_open(c.as_ptr()) }).unwrap()
}

fn handle(v: &Value) -> u64 {
    v["ok"]["handle"].as_u64().unwrap_or_else(|| panic!("не открылось: {v}"))
}

fn call(h: u64, req: Value) -> Value {
    let c = CString::new(req.to_string()).unwrap();
    // SAFETY: корректная C-строка.
    take(unsafe { opal_call(h, c.as_ptr()) }).unwrap()
}

fn ok(h: u64, req: Value) -> Value {
    let r = call(h, req.clone());
    assert!(r.get("err").is_none(), "{req} → {r}");
    r["ok"].clone()
}

/// Ждёт событие, подходящее под условие (как фоновый поток приложения).
fn expect(h: u64, what: &str, pick: impl Fn(&Value) -> bool) -> Value {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if let Some(e) = take(opal_next_event(h, 200)) {
            if pick(&e) {
                return e;
            }
        }
    }
    panic!("не дождались: {what}");
}

#[test]
fn two_apps_meet_and_chat_through_the_c_interface() {
    // Релей живёт в своём рантайме: вызовы Опала блокирующие и свой рантайм держат сами.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let relay = rt.block_on(async { support::start().await });
    let (da, db) = (TempDb::new("a"), TempDb::new("b"));

    assert_eq!(state(da.path()), 0, "хранилища ещё нет");
    let a = handle(&open(&da, &relay.url, Some("1234"), true));
    let b = handle(&open(&db, &relay.url, None, true));
    assert_eq!(state(da.path()), 2, "у Алисы PIN");
    assert_eq!(state(db.path()), 1, "у Боба без PIN");

    let invite = ok(a, json!({ "method": "create_invite", "name": "Боб" }));
    let link = invite["link"].as_str().unwrap();
    assert!(link.starts_with("opal://invite#"));
    assert_eq!(ok(a, json!({ "method": "pending" })).as_array().unwrap().len(), 1);

    let alice_at_b = ok(b, json!({ "method": "accept_invite", "link": link, "name": "Алиса", "text": "Привет из C!" }))["contact"]
        .as_str()
        .unwrap()
        .to_string();
    let added = expect(a, "контакт у Алисы", |e| e["type"] == "contact_added");
    let bob_at_a = added["contact"].as_str().unwrap().to_string();
    assert_eq!(bob_at_a, invite["id"].as_str().unwrap());
    expect(a, "первое сообщение", |e| e["type"] == "message" && e["message"]["text"] == "Привет из C!");

    let sent = ok(a, json!({ "method": "send", "contact": bob_at_a, "text": "И тебе привет" }));
    assert_eq!(sent["state"], "sending");
    expect(a, "доставлено", |e| e["type"] == "delivery" && e["seq"] == sent["seq"] && e["state"] == "sent");
    expect(b, "у Боба", |e| e["type"] == "message" && e["message"]["text"] == "И тебе привет");

    let history = ok(a, json!({ "method": "messages", "contact": bob_at_a, "limit": 10 }));
    // Служебная отметка «исчезающие: 1 неделя» (её ставит пригласивший) — не текст.
    let list = history.as_array().unwrap();
    assert!(list.iter().any(|m| m["timer"] == 604800), "новый чат — с исчезающими по умолчанию");
    let texts: Vec<_> =
        list.iter().filter(|m| m["timer"].is_null()).map(|m| m["text"].as_str().unwrap().to_string()).collect();
    assert_eq!(texts, ["Привет из C!", "И тебе привет"]);

    let contacts = ok(a, json!({ "method": "contacts" }));
    let codes = (contacts[0]["safety_code"].clone(), ok(b, json!({ "method": "contacts" }))[0]["safety_code"].clone());
    assert_eq!(codes.0, codes.1, "коды безопасности совпадают");
    assert_eq!(codes.0.as_str().unwrap().chars().filter(char::is_ascii_digit).count(), 60);

    ok(a, json!({ "method": "rename", "contact": bob_at_a, "name": "Боб (сосед)" }));
    assert_eq!(ok(a, json!({ "method": "contacts" }))[0]["name"], "Боб (сосед)");

    // Ошибки приходят понятными видами, а не падением.
    assert_eq!(call(a, json!({ "method": "send", "contact": bob_at_a, "text": "  " }))["err"]["kind"], "empty");
    assert_eq!(call(a, json!({ "method": "nope" }))["err"]["kind"], "bad_request");
    assert_eq!(call(999_999, json!({ "method": "status" }))["err"]["kind"], "stopped");
    assert_eq!(call(b, json!({ "method": "accept_invite", "link": "opal://invite#мусор", "name": "x", "text": "x" }))["err"]["kind"], "invite");

    // Свои мосты: сохраняются в базе, мусор — отдельная ошибка «bridges».
    let own = "obfs4 192.0.2.50:9001 89ABCDEF0123456789ABCDEF0123456789ABCDEF cert=BBBB iat-mode=0";
    assert_eq!(ok(a, json!({ "method": "set_bridges", "lines": [format!("Bridge {own}"), ""] }))["restarted"], false);
    assert_eq!(ok(a, json!({ "method": "bridges" })), json!([own]));
    assert_eq!(call(a, json!({ "method": "set_bridges", "lines": ["vanilla 192.0.2.9:443"] }))["err"]["kind"], "bridges");
    assert_eq!(ok(a, json!({ "method": "bridges" })), json!([own]), "ошибка не стирает сохранённое");
    let _ = alice_at_b;

    // Закрыть и открыть с PIN: неверный PIN — отдельный вид ошибки.
    opal_close(a);
    assert_eq!(open(&da, &relay.url, Some("0000"), false)["err"]["kind"], "wrong_pin");
    let a = handle(&open(&da, &relay.url, Some("1234"), false));
    assert_eq!(ok(a, json!({ "method": "contacts" })).as_array().unwrap().len(), 1);

    // Смена PIN, затем уничтожение.
    ok(a, json!({ "method": "change_pin", "old": "1234", "new": "4321" }));
    opal_close(a);
    let a = handle(&open(&da, &relay.url, Some("4321"), false));
    ok(a, json!({ "method": "wipe" }));
    assert_eq!(state(da.path()), 0, "после уничтожения хранилища нет");
    assert_eq!(call(a, json!({ "method": "status" }))["err"]["kind"], "stopped");
    assert!(!Path::new(da.path()).exists());

    opal_close(b);
}
