//! Мосты Tor и «лестница» путей в сеть.
//!
//! Там, где Tor заблокирован (РФ, корпоративные сети, VPN, которые режут Tor),
//! подключаемся к нему через мост — непубличный узел, трафик к которому
//! замаскирован подключаемым транспортом (pluggable transport):
//!
//! - **obfs4** — трафик похож на случайный шум; быстрый, но его научились
//!   распознавать по поведению;
//! - **WebTunnel** — выглядит как обычный HTTPS к обычному сайту;
//! - **Snowflake** — WebRTC через добровольцев-прокси, вход через CDN;
//!   медленнее, но заблокировать его очень трудно;
//! - **meek** — HTTPS через крупный CDN; самый медленный, последний шанс.
//!
//! Сами транспорты — отдельные программы Tor Project (lyrebird, в нём же с 2025 года
//! и Snowflake), которые Arti запускает по необходимости. Встроенные мосты
//! берутся из `pt_config.json` того же комплекта, что и программы.
//!
//! Прямого подключения к релеям в этой лестнице нет: оно не анонимно, и решать
//! о нём может только пользователь (docs/ARCHITECTURE.md, раздел 7).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::{Result, TransportError};

/// Через какой транспорт подключаться к мосту.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BridgeKind {
    Obfs4,
    WebTunnel,
    Snowflake,
    Meek,
}

impl BridgeKind {
    /// Порядок попыток: от быстрых к самым живучим.
    pub const LADDER: [BridgeKind; 4] = [Self::Obfs4, Self::WebTunnel, Self::Snowflake, Self::Meek];

    /// Имя транспорта в строке моста и в протоколе PT.
    pub fn protocol(self) -> &'static str {
        match self {
            Self::Obfs4 => "obfs4",
            Self::WebTunnel => "webtunnel",
            Self::Snowflake => "snowflake",
            Self::Meek => "meek_lite",
        }
    }

    /// Ключ в разделе `bridges` файла `pt_config.json`.
    fn config_key(self) -> &'static [&'static str] {
        match self {
            Self::Obfs4 => &["obfs4"],
            Self::WebTunnel => &["webtunnel"],
            Self::Snowflake => &["snowflake"],
            Self::Meek => &["meek", "meek-azure"],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Obfs4 => "obfs4",
            Self::WebTunnel => "WebTunnel",
            Self::Snowflake => "Snowflake",
            Self::Meek => "meek",
        }
    }
}

/// Путь в сеть Tor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    /// К Tor напрямую (провайдер видит, что вы пользуетесь Tor).
    Direct,
    /// Через мост.
    Bridge(BridgeKind),
}

impl Route {
    pub fn name(self) -> &'static str {
        match self {
            Self::Direct => "Tor напрямую",
            Self::Bridge(k) => k.name(),
        }
    }

    /// Неизменное имя для сохранения в настройках: `direct`, `obfs4`, `webtunnel`, …
    pub fn id(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Bridge(k) => k.protocol(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        if id == "direct" {
            return Some(Self::Direct);
        }
        BridgeKind::LADDER.into_iter().find(|k| k.protocol() == id).map(Self::Bridge)
    }
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Программы транспортов и список мостов к ним.
#[derive(Clone, Debug, Default)]
pub struct PluggableTransports {
    binaries: HashMap<BridgeKind, PathBuf>,
    bridges: HashMap<BridgeKind, Vec<String>>,
}

impl PluggableTransports {
    /// Пустая настройка: программы — [`set_binary`](Self::set_binary), мосты —
    /// [`add_bridges`](Self::add_bridges).
    pub fn new() -> Self {
        Self::default()
    }

    /// Какая программа обслуживает транспорт (lyrebird умеет obfs4, WebTunnel,
    /// meek и, с 2025 года, Snowflake).
    pub fn set_binary(&mut self, kind: BridgeKind, path: PathBuf) {
        self.binaries.insert(kind, path);
    }

    /// Добавляет мосты (например, полученные от друга или с bridges.torproject.org).
    /// Тип моста определяется по первому слову строки.
    pub fn add_bridges<I, S>(&mut self, lines: I) -> Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for line in lines {
            let line = normalize_line(line.as_ref());
            if line.is_empty() {
                continue;
            }
            let kind = kind_of_line(&line).ok_or_else(|| bad(format!("неизвестный транспорт: {line}")))?;
            if !arti_accepts(&line) {
                return Err(bad(format!("строка моста не подходит: {line}")));
            }
            self.bridges.entry(kind).or_default().push(line);
        }
        Ok(())
    }

    /// Комплект Tor Project (Tor Expert Bundle или каталог `pluggable_transports`
    /// из Tor Browser): по `pt_config.json` находит программы транспортов и
    /// встроенные мосты.
    pub fn from_bundle(dir: &Path) -> Result<Self> {
        let pt_dir = [dir.join("tor").join("pluggable_transports"), dir.join("pluggable_transports"), dir.to_path_buf()]
            .into_iter()
            .find(|d| d.join("pt_config.json").is_file())
            .ok_or_else(|| bad(format!("в {} нет pt_config.json", dir.display())))?;
        let json = std::fs::read_to_string(pt_dir.join("pt_config.json")).map_err(|e| bad(e.to_string()))?;
        let mut pts = Self::new();
        pts.add_builtin(&json, &pt_dir)?;
        Ok(pts)
    }

    /// Разбирает `pt_config.json`: раздел `pluggableTransports` (строки
    /// `ClientTransportPlugin obfs4,webtunnel exec ${pt_path}lyrebird.exe`) — какие
    /// программы что обслуживают, раздел `bridges` — встроенные мосты.
    pub fn add_builtin(&mut self, pt_config_json: &str, pt_dir: &Path) -> Result<()> {
        let config: Value = serde_json::from_str(pt_config_json).map_err(|e| bad(format!("pt_config.json: {e}")))?;
        if let Some(plugins) = config.get("pluggableTransports").and_then(Value::as_object) {
            for line in plugins.values().filter_map(Value::as_str) {
                let mut words = line.split_whitespace();
                if words.next() != Some("ClientTransportPlugin") {
                    continue;
                }
                let (Some(protocols), Some("exec"), Some(program)) = (words.next(), words.next(), words.next()) else {
                    continue;
                };
                // Программы с обязательными аргументами (conjure) пока не поддерживаем.
                if words.next().is_some() {
                    continue;
                }
                let program = pt_dir.join(program.trim_start_matches("${pt_path}"));
                for p in protocols.split(',') {
                    if let Some(kind) = BridgeKind::LADDER.into_iter().find(|k| k.protocol() == p) {
                        self.binaries.entry(kind).or_insert_with(|| program.clone());
                    }
                }
            }
        }
        let bridges = config.get("bridges").and_then(Value::as_object).ok_or_else(|| bad("pt_config.json: нет раздела bridges".into()))?;
        for kind in BridgeKind::LADDER {
            for key in kind.config_key() {
                if let Some(lines) = bridges.get(*key).and_then(Value::as_array) {
                    let lines = lines.iter().filter_map(Value::as_str).map(normalize_line);
                    // Встроенные мосты кладём в конец: свои (от друга) пробуем первыми.
                    // Строки, которые Arti не примет (например, встроенный meek без
                    // отпечатка ключа моста), молча пропускаем.
                    self.bridges
                        .entry(kind)
                        .or_default()
                        .extend(lines.filter(|l| kind_of_line(l) == Some(kind) && arti_accepts(l)));
                }
            }
        }
        Ok(())
    }

    /// Проверяет строки мостов (например, вставленные пользователем) и приводит их
    /// к виду, который понимает Arti: без «Bridge » в начале, без пустых строк.
    /// Неизвестный транспорт или строка, которую Arti не примет, — ошибка.
    pub fn parse_bridges<I, S>(lines: I) -> Result<Vec<String>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut out = Vec::new();
        for line in lines {
            let line = normalize_line(line.as_ref());
            if line.is_empty() {
                continue;
            }
            if kind_of_line(&line).is_none() {
                return Err(bad(format!("неизвестный транспорт: {line}")));
            }
            if !arti_accepts(&line) {
                return Err(bad(format!("строка моста не подходит: {line}")));
            }
            if !out.contains(&line) {
                out.push(line);
            }
        }
        Ok(out)
    }

    /// Свои мосты — в начало списков: их пробуем раньше встроенных (встроенные
    /// общеизвестны, и их блокируют первыми).
    pub fn prepend_bridges<I, S>(&mut self, lines: I) -> Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for line in Self::parse_bridges(lines)?.into_iter().rev() {
            let kind = kind_of_line(&line).expect("проверено в parse_bridges");
            let list = self.bridges.entry(kind).or_default();
            list.retain(|l| *l != line);
            list.insert(0, line);
        }
        Ok(())
    }

    /// Тип моста по его строке.
    pub fn kind_of(line: &str) -> Option<BridgeKind> {
        kind_of_line(&normalize_line(line))
    }

    /// Строки мостов данного типа.
    pub fn bridges(&self, kind: BridgeKind) -> &[String] {
        self.bridges.get(&kind).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Программа, которая обслуживает данный транспорт.
    pub fn binary(&self, kind: BridgeKind) -> Option<&Path> {
        self.binaries.get(&kind).map(PathBuf::as_path)
    }

    /// Все программы мостов (без повторов) — чтобы найти их процессы.
    pub fn binaries(&self) -> Vec<&Path> {
        let mut out: Vec<&Path> = self.binaries.values().map(PathBuf::as_path).collect();
        out.sort();
        out.dedup();
        out
    }

    /// Типы мостов, которые реально можно попробовать: есть и строки, и программа.
    pub fn available(&self) -> Vec<BridgeKind> {
        BridgeKind::LADDER
            .into_iter()
            .filter(|k| !self.bridges(*k).is_empty() && self.binary(*k).is_some_and(Path::is_file))
            .collect()
    }

    /// Оставляет только один тип мостов (для проверки отдельной ступени).
    pub fn retain_only(&mut self, kind: BridgeKind) {
        self.bridges.retain(|k, _| *k == kind);
    }
}

/// Мосты там, где Tor блокируют: сначала свежий WebTunnel (если Опал его уже
/// получил), потом живучие Snowflake и meek, и только потом obfs4 — встроенные
/// obfs4 там давно в списках блокировки.
const CENSORED_ORDER: [BridgeKind; 4] = [BridgeKind::WebTunnel, BridgeKind::Snowflake, BridgeKind::Meek, BridgeKind::Obfs4];

/// Порядок путей: сначала тот, что сработал в прошлый раз, затем Tor напрямую,
/// затем мосты. Где Tor блокируют (`bridges_first`), прямая попытка только
/// мешает: ждать её долго, и она заметна ТСПУ, — там сначала мосты, а напрямую
/// последним (вдруг человек уехал или включил VPN).
pub fn ladder(last_good: Option<Route>, pts: Option<&PluggableTransports>, bridges_first: bool) -> Vec<Route> {
    let available = pts.map(PluggableTransports::available).unwrap_or_default();
    let mut order: Vec<Route> = if bridges_first {
        let mut o: Vec<Route> = CENSORED_ORDER.into_iter().filter(|k| available.contains(k)).map(Route::Bridge).collect();
        o.push(Route::Direct);
        o
    } else {
        std::iter::once(Route::Direct).chain(available.into_iter().map(Route::Bridge)).collect()
    };
    if let Some(first) = last_good {
        if let Some(pos) = order.iter().position(|r| *r == first) {
            let r = order.remove(pos);
            order.insert(0, r);
        }
    }
    order
}

fn bad(msg: String) -> TransportError {
    TransportError::Tor(msg)
}

fn normalize_line(line: &str) -> String {
    let line = line.trim();
    line.strip_prefix("Bridge ").unwrap_or(line).trim().to_string()
}

/// Примет ли Arti строку моста (ему, в отличие от C-tor, обязателен отпечаток RSA).
fn arti_accepts(line: &str) -> bool {
    line.parse::<arti_client::config::BridgeConfigBuilder>().is_ok()
}

fn kind_of_line(line: &str) -> Option<BridgeKind> {
    let first = line.split_whitespace().next()?;
    BridgeKind::LADDER.into_iter().find(|k| k.protocol() == first || (first == "meek" && *k == BridgeKind::Meek))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_ids_roundtrip() {
        for r in [Route::Direct].into_iter().chain(BridgeKind::LADDER.into_iter().map(Route::Bridge)) {
            assert_eq!(Route::from_id(r.id()), Some(r));
        }
        assert_eq!(Route::from_id("carrier-pigeon"), None);
    }

    const CONFIG: &str = r#"{
        "recommendedDefault": "obfs4",
        "pluggableTransports": {
            "lyrebird": "ClientTransportPlugin meek_lite,obfs2,obfs3,obfs4,scramblesuit,webtunnel exec ${pt_path}lyrebird",
            "snowflake": "ClientTransportPlugin snowflake exec ${pt_path}lyrebird",
            "conjure": "ClientTransportPlugin conjure exec ${pt_path}conjure-client -registerURL https://example.net/api"
        },
        "bridges": {
            "obfs4": ["obfs4 192.0.2.1:443 0123456789ABCDEF0123456789ABCDEF01234567 cert=AAAA iat-mode=0"],
            "snowflake": ["snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 fingerprint=2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://example.net/"],
            "meek": [
                "meek_lite 192.0.2.18:80 BE776A53492E1E044A26F17306E1BC46A55A1625 url=https://example.org/ front=cdn.example.org",
                "meek_lite 192.0.2.20:80 url=https://example.org/ front=cdn.example.org"
            ]
        }
    }"#;

    fn with_fake_binaries() -> (PluggableTransports, PathBuf) {
        // Одна папка на все запуски: файлы в ней одинаковые, копиться нечему.
        let dir = std::env::temp_dir().join("opal-pt-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lyrebird"), b"").unwrap();
        let mut pts = PluggableTransports::new();
        pts.add_builtin(CONFIG, &dir).unwrap();
        (pts, dir)
    }

    #[test]
    fn reads_builtin_bridges() {
        let (pts, _) = with_fake_binaries();
        assert_eq!(pts.bridges(BridgeKind::Obfs4).len(), 1);
        assert_eq!(pts.bridges(BridgeKind::Snowflake).len(), 1);
        assert_eq!(pts.bridges(BridgeKind::Meek).len(), 1);
        assert!(pts.bridges(BridgeKind::WebTunnel).is_empty());
        assert_eq!(pts.available(), vec![BridgeKind::Obfs4, BridgeKind::Snowflake, BridgeKind::Meek]);
        assert_eq!(pts.binary(BridgeKind::Snowflake), pts.binary(BridgeKind::Obfs4));
        assert!(pts.binary(BridgeKind::Obfs4).unwrap().ends_with("lyrebird"));
    }

    #[test]
    fn user_bridges_go_first_and_need_known_transport() {
        let (mut pts, _) = with_fake_binaries();
        pts.add_bridges(["Bridge webtunnel 192.0.2.9:443 0123456789ABCDEF0123456789ABCDEF01234567 url=https://a.example/x"]).unwrap();
        assert_eq!(pts.bridges(BridgeKind::WebTunnel).len(), 1);
        assert!(pts.bridges(BridgeKind::WebTunnel)[0].starts_with("webtunnel "));
        assert!(pts.add_bridges(["vanilla 192.0.2.9:443"]).is_err());
    }

    #[test]
    fn prepended_bridges_come_before_builtin() {
        let (mut pts, _) = with_fake_binaries();
        let own = "obfs4 192.0.2.50:9001 89ABCDEF0123456789ABCDEF0123456789ABCDEF cert=BBBB iat-mode=0";
        pts.prepend_bridges(["", &format!("Bridge {own}"), own]).unwrap();
        let list = pts.bridges(BridgeKind::Obfs4);
        assert_eq!(list.len(), 2, "повтор и пустые строки отброшены");
        assert_eq!(list[0], own);
        assert_eq!(PluggableTransports::kind_of(&format!("Bridge {own}")), Some(BridgeKind::Obfs4));
        assert!(PluggableTransports::parse_bridges(["obfs4 not-an-address"]).is_err());
        assert!(PluggableTransports::parse_bridges(["vanilla 192.0.2.9:443"]).is_err());
        assert!(PluggableTransports::parse_bridges(["  ", ""]).unwrap().is_empty());
    }

    #[test]
    fn ladder_order() {
        let (pts, _) = with_fake_binaries();
        assert_eq!(
            ladder(None, Some(&pts), false),
            vec![
                Route::Direct,
                Route::Bridge(BridgeKind::Obfs4),
                Route::Bridge(BridgeKind::Snowflake),
                Route::Bridge(BridgeKind::Meek)
            ]
        );
        let remembered = ladder(Some(Route::Bridge(BridgeKind::Snowflake)), Some(&pts), false);
        assert_eq!(remembered[0], Route::Bridge(BridgeKind::Snowflake));
        assert_eq!(remembered.len(), 4);
        assert_eq!(ladder(None, None, false), vec![Route::Direct]);
        // Где Tor блокируют: сначала живучие мосты, obfs4 после них, напрямую — последним.
        assert_eq!(
            ladder(None, Some(&pts), true),
            vec![
                Route::Bridge(BridgeKind::Snowflake),
                Route::Bridge(BridgeKind::Meek),
                Route::Bridge(BridgeKind::Obfs4),
                Route::Direct
            ]
        );
        let remembered = ladder(Some(Route::Bridge(BridgeKind::Obfs4)), Some(&pts), true);
        assert_eq!(remembered[0], Route::Bridge(BridgeKind::Obfs4), "сработавший путь — всё равно первый");
        assert_eq!(ladder(None, None, true), vec![Route::Direct]);
    }

    #[test]
    fn missing_binary_disables_kind() {
        let (mut pts, dir) = with_fake_binaries();
        pts.set_binary(BridgeKind::Snowflake, dir.join("nope"));
        assert!(!pts.available().contains(&BridgeKind::Snowflake));
        pts.retain_only(BridgeKind::Obfs4);
        assert_eq!(pts.available(), vec![BridgeKind::Obfs4]);
    }
}
