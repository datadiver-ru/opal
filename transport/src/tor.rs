//! Tor (Arti) — все соединения с релеями идут только через него.
//!
//! Релей видит выходной узел Tor, а не IP пользователя. Чтобы релей (или
//! несколько сговорившихся релеев) не мог связать разные контакты одного
//! человека по общему выходному узлу, у каждого контакта своя «цепочка» —
//! [`Circuit`]: соединения разных контактов никогда не делят одну цепь Tor
//! (docs/ARCHITECTURE.md, раздел 7).
//!
//! Путь в сеть Tor выбирает «лестница» ([`crate::bridges`]): Tor напрямую, а
//! если он заблокирован — мосты obfs4, WebTunnel, Snowflake, meek. На каждой
//! ступени свой клиент Tor со своими каталогами; неудачный усыпляется.
//!
//! Каталог сети Tor кэшируется в `cache_dir`, состояние (стражи и т.п.) — в
//! `state_dir`. Пути передаёт приложение; они должны быть в ASCII (Windows с
//! кириллицей в профиле — см. README).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arti_client::config::pt::TransportConfigBuilder;
use arti_client::config::{BoolOrAuto, BridgeConfigBuilder, CfgPath, TorClientConfigBuilder};
use arti_client::{BootstrapBehavior, DataStream, DormantMode, IsolationToken, StreamPrefs, TorClient, TorClientConfig};
use futures_util::StreamExt;
use tokio::time::{timeout, Instant};
use tokio_tungstenite::tungstenite::http::Uri;
use tokio_tungstenite::MaybeTlsStream;
use tor_rtcompat::PreferredRuntime;

use crate::bridges::{ladder, PluggableTransports, Route};
use crate::ptproc::PtProcesses;
use crate::error::{Result, TransportError};
use crate::relay::RelayConnection;

/// Сколько ждать подключения к Tor на одной ступени лестницы. Первый запуск
/// (скачивание каталога) через Snowflake может занять пару минут.
pub const DEFAULT_STAGE_TIMEOUT: Duration = Duration::from_secs(90);
/// Прямому Tor столько не нужно: если он не заблокирован, подключается за секунды.
pub const DEFAULT_DIRECT_TIMEOUT: Duration = Duration::from_secs(45);
/// Пока подключение продвигается (скачивается каталог), ступень не обрывается
/// по `stage_timeout`, но и не дольше, чем столько её пределов подряд. Медленный
/// мост, качающий каталог, лучше дождаться, чем бросить на полпути.
pub const STAGE_STRETCH: u32 = 4;
/// Сколько раз пробовать подключиться к релею, каждый раз через новую цепь.
pub const CONNECT_ATTEMPTS: usize = 3;
/// Предел на одну попытку: цепь, поток через выходной узел, TLS и WebSocket.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(45);

/// Где Tor хранит своё.
#[derive(Clone, Debug)]
pub struct TorDirs {
    pub state: PathBuf,
    pub cache: PathBuf,
}

impl TorDirs {
    /// `base/state` и `base/cache`.
    pub fn under(base: &Path) -> Self {
        Self { state: base.join("state"), cache: base.join("cache") }
    }

    /// Свои подкаталоги у каждого пути: `state/obfs4`, `cache/obfs4` и т.д.
    fn for_route(&self, route: Route) -> Self {
        let key = match route {
            Route::Direct => "direct",
            Route::Bridge(kind) => kind.protocol(),
        };
        Self { state: self.state.join(key), cache: self.cache.join(key) }
    }
}

/// Как запускать Tor.
#[derive(Clone, Debug)]
pub struct TorOptions {
    pub dirs: TorDirs,
    /// Транспорты и мосты; `None` — только Tor напрямую.
    pub transports: Option<PluggableTransports>,
    /// Путь, сработавший в прошлый раз, — его пробуем первым.
    pub last_good: Option<Route>,
    /// Сколько ждать на ступени с мостом.
    pub stage_timeout: Duration,
    /// Сколько ждать прямого подключения.
    pub direct_timeout: Duration,
    /// Tor в этой стране блокируют: мосты пробовать раньше прямого пути.
    pub bridges_first: bool,
}

impl TorOptions {
    pub fn new(dirs: TorDirs) -> Self {
        Self {
            dirs,
            transports: None,
            last_good: None,
            stage_timeout: DEFAULT_STAGE_TIMEOUT,
            direct_timeout: DEFAULT_DIRECT_TIMEOUT,
            bridges_first: false,
        }
    }
}

/// Соединение с релеем через Tor.
pub type TorRelayConnection = RelayConnection<MaybeTlsStream<DataStream>>;

/// Изолированная группа соединений: всё, что связано с одним контактом.
///
/// Соединения с одинаковым `Circuit` могут делить цепь Tor, с разными — никогда.
/// Копии (`clone`) — та же группа. Если выходной узел цепи перестал отвечать,
/// группа переезжает на новую цепь ([`Circuit::renew`]) — по-прежнему ни с кем
/// не общую.
#[derive(Clone, Debug)]
pub struct Circuit {
    token: Arc<Mutex<IsolationToken>>,
}

impl Circuit {
    pub fn new() -> Self {
        Self { token: Arc::new(Mutex::new(IsolationToken::new())) }
    }

    fn token(&self) -> IsolationToken {
        *self.token.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Дальше — через новую цепь.
    pub fn renew(&self) {
        *self.token.lock().unwrap_or_else(|e| e.into_inner()) = IsolationToken::new();
    }
}

impl Default for Circuit {
    fn default() -> Self {
        Self::new()
    }
}

/// Запущенный клиент Tor.
#[derive(Clone)]
pub struct Tor {
    client: Arc<TorClient<PreferredRuntime>>,
    route: Route,
}

impl Tor {
    /// Запускает Tor только напрямую, без мостов.
    pub async fn start(dirs: TorDirs) -> Result<Self> {
        Self::start_with(TorOptions::new(dirs), |_| {}).await
    }

    /// Запускает Tor, перебирая пути по лестнице, пока один не подключится.
    /// `on_stage` вызывается перед каждой попыткой (для экрана «Подключаюсь…»).
    /// Путь, который сработал, — [`Tor::route`]; приложению стоит его запомнить
    /// и передать в [`TorOptions::last_good`] при следующем запуске.
    pub async fn start_with(options: TorOptions, on_stage: impl FnMut(Route)) -> Result<Self> {
        Self::start_with_progress(options, on_stage, |_, _| {}).await
    }

    /// То же, и `on_progress(путь, проценты)` — по мере загрузки каталога и
    /// подключения к узлам (только когда число процентов выросло).
    pub async fn start_with_progress(
        options: TorOptions,
        mut on_stage: impl FnMut(Route),
        mut on_progress: impl FnMut(Route, u8),
    ) -> Result<Self> {
        let order = ladder(options.last_good, options.transports.as_ref(), options.bridges_first);
        let mut failures = Vec::new();
        for route in order {
            on_stage(route);
            match Self::start_route(&options, route, |pct| on_progress(route, pct)).await {
                Ok(tor) => return Ok(tor),
                Err(e) => failures.push(format!("{route}: {e}")),
            }
        }
        Err(TransportError::Tor(format!("ни один путь не сработал — {}", failures.join("; "))))
    }

    /// Подключается только одним путём `route`, без лестницы, — например, чтобы
    /// перейти на свежий WebTunnel, пока работает прежний клиент.
    pub async fn start_route(options: &TorOptions, route: Route, mut on_progress: impl FnMut(u8)) -> Result<Self> {
        // На каждой ступени — свежий клиент со своим каталогом: переключать
        // мосты «на ходу» у одного клиента ненадёжно (отложенные повторы к
        // недоступным узлам портят следующие ступени), а свои стражи у каждого
        // пути — так же устроен и обычный Tor.
        let config = config_for(&options.dirs.for_route(route), options.transports.as_ref(), route)?;
        // Какие мосты уже запущены — чтобы при неудаче закрыть только запущенные этой попыткой.
        let before = PtProcesses::snapshot(options.transports.iter().flat_map(|t| t.binaries()));
        let client = TorClient::builder()
            .config(config)
            .bootstrap_behavior(BootstrapBehavior::Manual)
            .create_unbootstrapped_async()
            .await
            .map_err(tor_err)?;
        let limit = if route == Route::Direct { options.direct_timeout } else { options.stage_timeout };
        match bootstrap_with_progress(&client, limit, &mut on_progress).await {
            Ok(()) => Ok(Self { client, route }),
            Err(e) => {
                // Неудачный клиент усыпляем, чтобы он не стучался в сеть, а его мост
                // закрываем: сам Arti молчащий lyrebird не закроет (ptproc.rs).
                client.set_dormant(DormantMode::Soft);
                before.newer().stop();
                Err(TransportError::Tor(e))
            }
        }
    }
    /// Каким путём подключились.
    pub fn route(&self) -> Route {
        self.route
    }

    /// Сколько копий этого клиента ещё живо (у контактов, в задачах). Когда
    /// осталась одна — прежним клиентом больше никто не пользуется.
    pub fn users(&self) -> usize {
        Arc::strong_count(&self.client)
    }

    /// Клиент больше не главный (Опал перешёл на другой путь): фоновую работу
    /// прекращает, но ещё открытые через него соединения доживают своё.
    pub fn retire(&self) {
        self.client.set_dormant(DormantMode::Soft);
    }

    /// Открывает поток Tor к релею в цепочке контакта и поднимает поверх него
    /// TLS и WebSocket. DNS разрешает выходной узел, а не наша машина.
    ///
    /// Выходные узлы иногда не отвечают, а часть релеев ограничивает Tor, — тогда
    /// повторяем через новую цепь (до [`CONNECT_ATTEMPTS`] попыток).
    pub async fn connect_relay(&self, url: &str, circuit: &Circuit) -> Result<TorRelayConnection> {
        let target = RelayTarget::parse(url)?;
        let mut last = None;
        for attempt in 0..CONNECT_ATTEMPTS {
            if attempt > 0 {
                circuit.renew();
            }
            let mut prefs = StreamPrefs::new();
            prefs.set_isolation(circuit.token());
            prefs.connect_to_onion_services(BoolOrAuto::Explicit(true));
            let once = async {
                let stream = self
                    .client
                    .connect_with_prefs((target.host.as_str(), target.port), &prefs)
                    .await
                    .map_err(|e| TransportError::Connect(e.to_string()))?;
                RelayConnection::connect_over(url, stream).await
            };
            match timeout(CONNECT_TIMEOUT, once).await {
                Ok(Ok(conn)) => return Ok(conn),
                Ok(Err(e)) => last = Some(e),
                Err(_) => last = Some(TransportError::Timeout),
            }
        }
        Err(last.unwrap_or(TransportError::Disconnected))
    }
}

impl Tor {
    /// Свежие мосты для страны `country` (две буквы) от Tor Project — через Tor,
    /// по отдельной цепочке (не той, что у контактов). См. [`crate::moat`].
    pub async fn fetch_bridges(&self, country: &str) -> Result<Vec<String>> {
        use crate::moat::{HOST, PATH};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let body = crate::moat::request(country);
        let mut prefs = StreamPrefs::new();
        prefs.set_isolation(IsolationToken::new());
        let once = async {
            let stream = self
                .client
                .connect_with_prefs((HOST, 443), &prefs)
                .await
                .map_err(|e| TransportError::Connect(e.to_string()))?;
            crate::relay::ensure_tls_provider();
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
            let name = rustls::pki_types::ServerName::try_from(HOST).map_err(|e| TransportError::Connect(e.to_string()))?;
            let mut tls = tokio_rustls::TlsConnector::from(Arc::new(config))
                .connect(name, stream)
                .await
                .map_err(|e| TransportError::Connect(e.to_string()))?;
            // Только необходимое: без User-Agent и прочих примет клиента.
            let request = format!(
                "POST {PATH} HTTP/1.1\r\nHost: {HOST}\r\nContent-Type: application/vnd.api+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            tls.write_all(request.as_bytes()).await.map_err(|e| TransportError::Connect(e.to_string()))?;
            tls.flush().await.map_err(|e| TransportError::Connect(e.to_string()))?;
            let mut raw = Vec::new();
            match (&mut tls).take(1 << 20).read_to_end(&mut raw).await {
                Ok(_) => {}
                // Сервер может закрыть соединение без close_notify — ответ уже у нас.
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && !raw.is_empty() => {}
                Err(e) => return Err(TransportError::Connect(e.to_string())),
            }
            Ok(raw)
        };
        let raw = timeout(Duration::from_secs(90), once).await.map_err(|_| TransportError::Timeout)??;
        let (status, body) = crate::moat::http_response(&raw)?;
        if status != 200 {
            return Err(TransportError::Tor(format!("сервис мостов ответил {status}")));
        }
        crate::moat::parse(&body)
    }
}

fn tor_err(e: impl std::fmt::Display) -> TransportError {
    TransportError::Tor(e.to_string())
}

/// Настройка Tor для одной ступени лестницы.
/// Подключает клиент Tor. `idle` — сколько ждать без продвижения: каждый шаг
/// вперёд (например, очередная часть каталога) снова даёт столько же времени,
/// но всего не больше `idle × STAGE_STRETCH`.
async fn bootstrap_with_progress(
    client: &TorClient<PreferredRuntime>,
    idle: Duration,
    report: &mut impl FnMut(u8),
) -> std::result::Result<(), String> {
    let started = Instant::now();
    let cap = started + idle * STAGE_STRETCH;
    let mut deadline = started + idle;
    let mut best = client.bootstrap_status().as_frac();
    let mut events = client.bootstrap_events();
    let boot = client.bootstrap();
    tokio::pin!(boot);
    // bootstrap() успешен уже при свежем каталоге в кэше — даже если сеть
    // недоступна. Поэтому ждём ещё и настоящего соединения с узлом Tor.
    let mut booted = false;
    loop {
        if booted && client.bootstrap_status().ready_for_traffic() {
            return Ok(());
        }
        tokio::select! {
            r = &mut boot, if !booted => {
                r.map_err(|e| e.to_string())?;
                booted = true;
            }
            status = events.next() => {
                let Some(status) = status else { return Err("Tor остановился".into()) };
                let frac = status.as_frac();
                if frac > best + 0.005 {
                    let (was, now) = ((best * 100.0) as u8, (frac * 100.0).min(100.0) as u8);
                    best = frac;
                    deadline = (Instant::now() + idle).min(cap);
                    if now > was {
                        report(now);
                    }
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                let secs = started.elapsed().as_secs();
                return Err(if best > 0.0 {
                    format!("подключение застряло на {:.0}% ({secs} с)", best * 100.0)
                } else {
                    format!("не подключился за {secs} с")
                });
            }
        }
    }
}

fn config_for(dirs: &TorDirs, pts: Option<&PluggableTransports>, route: Route) -> Result<TorClientConfig> {
    let mut builder = TorClientConfigBuilder::from_directories(&dirs.state, &dirs.cache);
    match route {
        Route::Direct => {
            builder.bridges().enabled(BoolOrAuto::Explicit(false));
        }
        Route::Bridge(kind) => {
            let pts = pts.ok_or_else(|| tor_err("мосты не настроены"))?;
            for line in pts.bridges(kind) {
                let bridge: BridgeConfigBuilder = line.parse().map_err(|e| tor_err(format!("строка моста: {e}")))?;
                builder.bridges().bridges().push(bridge);
            }
            let mut transport = TransportConfigBuilder::default();
            transport
                .protocols(vec![kind.protocol().parse().map_err(tor_err)?])
                .path(CfgPath::new_literal(pts.binary(kind).ok_or_else(|| tor_err(format!("нет программы для {}", kind.name())))?))
                .run_on_startup(false);
            builder.bridges().transports().push(transport);
            builder.bridges().enabled(BoolOrAuto::Explicit(true));
        }
    }
    builder.build().map_err(tor_err)
}

/// Куда подключаться: хост и порт из `wss://` или `ws://` (последний — только .onion).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RelayTarget {
    pub host: String,
    pub port: u16,
}

impl RelayTarget {
    pub fn parse(url: &str) -> Result<Self> {
        let bad = |why: &str| TransportError::RelayUrl(why.to_string());
        let uri: Uri = url.parse().map_err(|_| bad("не разбирается"))?;
        let host = uri.host().ok_or_else(|| bad("нет хоста"))?.trim_matches(|c| c == '[' || c == ']');
        if host.is_empty() {
            return Err(bad("нет хоста"));
        }
        let onion = host.to_ascii_lowercase().ends_with(".onion");
        let default_port = match uri.scheme_str() {
            Some("wss") => 443,
            // Без TLS — только внутри сети Tor: там шифрование и проверку подлинности
            // даёт сам адрес .onion. Открытый ws:// через выходной узел недопустим.
            Some("ws") if onion => 80,
            Some("ws") => return Err(bad("ws:// разрешён только для .onion")),
            _ => return Err(bad("нужна схема wss://")),
        };
        Ok(Self { host: host.to_string(), port: uri.port_u16().unwrap_or(default_port) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(host: &str, port: u16) -> RelayTarget {
        RelayTarget { host: host.into(), port }
    }

    #[test]
    fn parses_relay_urls() {
        assert_eq!(RelayTarget::parse("wss://nos.lol").unwrap(), target("nos.lol", 443));
        assert_eq!(RelayTarget::parse("wss://relay.example.com:7447/path").unwrap(), target("relay.example.com", 7447));
        let onion = "ws://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuv.onion";
        assert_eq!(RelayTarget::parse(onion).unwrap().port, 80);
    }

    #[test]
    fn refuses_plaintext_and_other_schemes() {
        assert!(RelayTarget::parse("ws://nos.lol").is_err());
        assert!(RelayTarget::parse("https://nos.lol").is_err());
        assert!(RelayTarget::parse("nos.lol").is_err());
        assert!(RelayTarget::parse("").is_err());
    }

    #[test]
    fn circuits_are_distinct() {
        let a = Circuit::new();
        let b = Circuit::new();
        assert_ne!(a.token(), b.token());
        let a2 = a.clone();
        let before = a.token();
        a2.renew();
        assert_ne!(a.token(), before, "копия — та же группа, переезжает вместе");
        assert_ne!(a.token(), b.token());
    }
}
