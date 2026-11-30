//! Как движок выходит в сеть: через Tor (всегда по умолчанию) или напрямую —
//! только по явному согласию пользователя (docs/ARCHITECTURE.md, раздел 7).

use std::time::Duration;

use opal_transport::{Circuit, RelayConnection, RelayPool, Tor, TransportError};
use tokio::time::timeout;

/// Сколько ждать прямого соединения (через Tor свои пределы — в transport/tor.rs).
const DIRECT_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub(crate) enum Net {
    Tor(Tor),
    /// Без Tor: релей видит IP. Только с согласия пользователя.
    Direct,
}

/// Готовое соединение, которое осталось положить в пул. Соединения строятся в
/// отдельной задаче (через Tor это десятки секунд), а пул принадлежит задаче контакта.
pub(crate) type Ready = Box<dyn FnOnce(&mut RelayPool) + Send>;

pub(crate) async fn connect(net: &Net, url: &str, circuit: &Circuit) -> Result<Ready, TransportError> {
    match net {
        Net::Tor(tor) => {
            let conn = tor.connect_relay(url, circuit).await?;
            Ok(Box::new(move |pool: &mut RelayPool| pool.add(conn)))
        }
        Net::Direct => {
            let conn = timeout(DIRECT_CONNECT_TIMEOUT, RelayConnection::connect_direct(url))
                .await
                .map_err(|_| TransportError::Timeout)??;
            Ok(Box::new(move |pool: &mut RelayPool| pool.add(conn)))
        }
    }
}

/// Подключается ко всем релеям сразу, все — в одной цепочке контакта.
pub(crate) async fn connect_all(net: Net, urls: Vec<String>, circuit: Circuit) -> Vec<(String, Result<Ready, TransportError>)> {
    let attempts = urls.into_iter().map(|url| {
        let net = net.clone();
        let circuit = circuit.clone();
        async move {
            let r = connect(&net, &url, &circuit).await;
            (url, r)
        }
    });
    futures_util::future::join_all(attempts).await
}
