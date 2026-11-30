//! Свежие мосты от Tor Project — так же, как это делает Tor Browser
//! («Connection Assist»): сервис мостов Tor Project по стране пользователя
//! отвечает, какие мосты там сейчас работают, и сразу даёт их строки
//! (WebTunnel, obfs4). Без капчи и без поиска мостов вручную.
//!
//! Встроить мосты в приложение заранее нельзя: публичный мост быстро попадает в
//! списки блокировки — со встроенными obfs4 Tor Browser в РФ так и вышло. Поэтому
//! мосты берутся свежими, когда Опал уже в Tor (хотя бы через медленный, но
//! живучий Snowflake), и сохраняются для следующих запусков.
//!
//! Запрос идёт **через Tor** (выходной узел, обычный HTTPS), поэтому сервис не
//! видит, кто спрашивает; страну Опал сообщает сам — по ней сервис и выбирает
//! мосты. Заголовков, по которым можно узнать Опал, в запросе нет.

use serde_json::{json, Value};

use crate::bridges::{BridgeKind, PluggableTransports};
use crate::error::{Result, TransportError};

/// Сервис мостов Tor Project.
pub const HOST: &str = "bridges.torproject.org";
pub const PATH: &str = "/moat/circumvention/settings";

/// Сколько мостов каждого вида сохранять.
const KEEP_PER_KIND: usize = 4;

/// Тело запроса: страна (ISO 3166-1, две буквы) и нужные виды мостов.
pub fn request(country: &str) -> String {
    json!({ "country": country.to_ascii_lowercase(), "transports": ["webtunnel", "obfs4"] }).to_string()
}

/// Ответ сервиса → строки мостов (сначала WebTunnel, потом obfs4).
/// Пустой список — для этой страны особые мосты не нужны (или их не дали).
pub fn parse(body: &[u8]) -> Result<Vec<String>> {
    let v: Value = serde_json::from_slice(body).map_err(|e| moat_err(format!("ответ не JSON: {e}")))?;
    if let Some(errors) = v.get("errors").and_then(Value::as_array) {
        let detail = errors.first().and_then(|e| e.get("detail")).and_then(Value::as_str).unwrap_or("ошибка сервиса");
        return Err(moat_err(detail.to_string()));
    }
    let mut webtunnel = Vec::new();
    let mut obfs4 = Vec::new();
    for setting in v.get("settings").and_then(Value::as_array).into_iter().flatten() {
        let Some(lines) = setting.pointer("/bridges/bridge_strings").and_then(Value::as_array) else { continue };
        for line in lines.iter().filter_map(Value::as_str) {
            // Каждая строка проверяется так же строго, как введённая вручную.
            let Ok(mut ok) = PluggableTransports::parse_bridges([line]) else { continue };
            let Some(line) = ok.pop() else { continue };
            match PluggableTransports::kind_of(&line) {
                Some(BridgeKind::WebTunnel) if webtunnel.len() < KEEP_PER_KIND && !webtunnel.contains(&line) => webtunnel.push(line),
                Some(BridgeKind::Obfs4) if obfs4.len() < KEEP_PER_KIND && !obfs4.contains(&line) => obfs4.push(line),
                _ => {}
            }
        }
    }
    webtunnel.extend(obfs4);
    Ok(webtunnel)
}

fn moat_err(msg: String) -> TransportError {
    TransportError::Tor(format!("сервис мостов: {msg}"))
}

/// Разбор ответа HTTP/1.1: код и тело (с учётом `Transfer-Encoding: chunked`).
pub(crate) fn http_response(raw: &[u8]) -> Result<(u16, Vec<u8>)> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| moat_err("обрезанный ответ".into()))?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| moat_err("заголовки не текст".into()))?;
    let body = &raw[split + 4..];
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or_else(|| moat_err("нет кода ответа".into()))?;
    let chunked = lines.any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    if !chunked {
        return Ok((status, body.to_vec()));
    }
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let end = rest.windows(2).position(|w| w == b"\r\n").ok_or_else(|| moat_err("битый chunked".into()))?;
        let size_line = std::str::from_utf8(&rest[..end]).map_err(|_| moat_err("битый chunked".into()))?;
        let size = usize::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16).map_err(|_| moat_err("битый chunked".into()))?;
        rest = &rest[end + 2..];
        if size == 0 {
            return Ok((status, out));
        }
        if rest.len() < size + 2 {
            return Err(moat_err("битый chunked".into()));
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WT: &str = "webtunnel [2001:db8::1]:443 0123456789ABCDEF0123456789ABCDEF01234567 url=https://a.example/path ver=0.0.1";
    const O4: &str = "obfs4 192.0.2.7:443 89ABCDEF0123456789ABCDEF0123456789ABCDEF cert=AAAA iat-mode=0";

    #[test]
    fn request_names_country_and_transports() {
        let v: Value = serde_json::from_str(&request("RU")).unwrap();
        assert_eq!(v["country"], "ru");
        assert_eq!(v["transports"], json!(["webtunnel", "obfs4"]));
    }

    #[test]
    fn webtunnel_first_and_junk_dropped() {
        let body = json!({
            "settings": [
                { "bridges": { "type": "obfs4", "source": "bridgedb", "bridge_strings": [O4, "obfs4 мусор"] } },
                { "bridges": { "type": "snowflake", "source": "builtin" } },
                { "bridges": { "type": "webtunnel", "source": "bridgedb", "bridge_strings": [WT, WT] } }
            ],
            "country": "ru"
        });
        let got = parse(body.to_string().as_bytes()).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(PluggableTransports::kind_of(&got[0]), Some(BridgeKind::WebTunnel));
        assert_eq!(PluggableTransports::kind_of(&got[1]), Some(BridgeKind::Obfs4));
    }

    #[test]
    fn service_errors_and_empty_settings() {
        let err = json!({ "errors": [{ "code": 404, "detail": "no settings" }] });
        assert!(parse(err.to_string().as_bytes()).is_err());
        assert!(parse(br#"{"settings": [], "country": "de"}"#).unwrap().is_empty());
        assert!(parse(b"<html>").is_err());
    }

    #[test]
    fn http_plain_and_chunked() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"a\":1}";
        assert_eq!(http_response(plain).unwrap(), (200, b"{\"a\":1}".to_vec()));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        assert_eq!(http_response(chunked).unwrap(), (200, b"{\"a\":1}".to_vec()));
        assert!(http_response(b"HTTP/1.1 200").is_err());
    }
}
