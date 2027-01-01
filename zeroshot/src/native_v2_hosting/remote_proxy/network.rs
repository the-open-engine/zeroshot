//! Establish an opaque stream for the workload's own TLS. Never send attempt
//! headers to the runner's forward proxy or retry a refused proxy as direct.
use hyper_rustls::{HttpsConnectorBuilder, MaybeHttpsStream};
use hyper_util::{
    client::{
        legacy::connect::{
            HttpConnector,
            proxy::{SocksV4, SocksV5, Tunnel},
        },
        proxy::matcher::Matcher,
    },
    rt::TokioIo,
};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::http::Uri;
use tower_service::Service as _;

type Stream = TokioIo<MaybeHttpsStream<TokioIo<TcpStream>>>;

pub(super) async fn connect(network: &Matcher, dst: Uri) -> Result<Stream, ()> {
    let mut tcp = HttpConnector::new();
    tcp.enforce_http(false);
    let Some(proxy) = network.intercept(&dst) else {
        return tcp
            .call(dst)
            .await
            .map(Into::into)
            .map(TokioIo::new)
            .map_err(|_| ());
    };
    let uri = proxy.uri().clone();
    let stream = match uri.scheme_str() {
        Some("http") => {
            let mut tunnel = Tunnel::new(uri, tcp);
            if let Some(auth) = proxy.basic_auth() {
                tunnel = tunnel.with_auth(auth.clone());
            }
            tunnel.call(dst).await.map_err(|_| ())?.into()
        }
        Some("https") => {
            let tls = HttpsConnectorBuilder::new()
                .with_native_roots()
                .map_err(|_| ())?
                .https_only()
                .enable_http1()
                .build();
            let mut tunnel = Tunnel::new(uri, tls);
            if let Some(auth) = proxy.basic_auth() {
                tunnel = tunnel.with_auth(auth.clone());
            }
            tunnel.call(dst).await.map_err(|_| ())?
        }
        Some(scheme @ ("socks4" | "socks4a")) => {
            let local = scheme == "socks4";
            SocksV4::new(uri, tcp)
                .local_dns(local)
                .call(dst)
                .await
                .map_err(|_| ())?
                .into()
        }
        Some(scheme @ ("socks5" | "socks5h")) => {
            let local = scheme == "socks5";
            let mut socks = SocksV5::new(uri, tcp).local_dns(local);
            if let Some((user, password)) = proxy.raw_auth() {
                socks = socks.with_auth(user.into(), password.into());
            }
            socks.call(dst).await.map_err(|_| ())?.into()
        }
        _ => return Err(()),
    };
    Ok(TokioIo::new(stream))
}
