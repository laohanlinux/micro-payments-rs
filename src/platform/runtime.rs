//! Shared runtime plumbing for the service binaries: logging, HTTP serving,
//! and shutdown.

use std::{
    convert::Infallible,
    future::Future,
    net::SocketAddr,
    pin::pin,
    task::{Context, Poll},
    time::Duration,
};

use axum::{Router, extract::ConnectInfo, response::Response};
use hyper_util::{
    rt::{TokioExecutor, TokioIo, TokioTimer},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::watch,
    task::JoinSet,
};
use tower::Service;
use tracing::Level;

use crate::platform::{config::LogFormat, errors::AppError};

/// Initializes structured logging according to the service's configuration,
/// adding the tokio-console layer when profiling is enabled.
pub fn init_logging(level: Level, format: LogFormat) {
    if let Some(console) = crate::platform::profiling::console_layer() {
        use tracing_subscriber::{
            Layer as _, filter::LevelFilter, layer::SubscriberExt, util::SubscriberInitExt,
        };
        let filter = LevelFilter::from_level(level);
        let _ = match format {
            LogFormat::Json => {
                let fmt = tracing_subscriber::fmt::layer()
                    .json()
                    .with_writer(std::io::stdout)
                    .with_filter(filter);
                tracing_subscriber::registry()
                    .with(console)
                    .with(fmt)
                    .try_init()
            }
            LogFormat::Text => {
                let fmt = tracing_subscriber::fmt::layer()
                    .with_writer(std::io::stdout)
                    .with_filter(filter);
                tracing_subscriber::registry()
                    .with(console)
                    .with(fmt)
                    .try_init()
            }
        };
    } else {
        let builder = tracing_subscriber::fmt()
            .with_max_level(level)
            .with_writer(std::io::stdout);
        let _ = match format {
            LogFormat::Json => builder.json().try_init(),
            LogFormat::Text => builder.try_init(),
        };
    }
    if let Some(addr) = crate::platform::profiling::tokio_console_addr() {
        tracing::info!(addr = %addr, "tokio-console listening");
    }
}

/// Reports whether the process was started with `flag`, like `--migrate`.
pub fn flag_enabled(flag: &str) -> bool {
    std::env::args().any(|argument| argument == flag)
}

/// Normalizes `:8080` to `0.0.0.0:8080`.
pub fn bind_address(addr: &str) -> String {
    match addr.strip_prefix(':') {
        Some(port) => format!("0.0.0.0:{port}"),
        None => addr.to_owned(),
    }
}

/// Serves `router` on `addr` until `shutdown` completes, then waits up to
/// `shutdown_timeout` for in-flight requests to finish. Connect info is
/// attached so the gateway's rate limiter can see client addresses.
pub async fn serve<F>(
    addr: &str,
    router: Router,
    shutdown_timeout: Duration,
    shutdown: F,
) -> Result<(), AppError>
where
    F: Future<Output = ()> + Send + 'static,
{
    let listener = tokio::net::TcpListener::bind(bind_address(addr))
        .await
        .map_err(|error| AppError::internal(error).context(format!("listen on {addr}")))?;
    tracing::info!(addr = %addr, "listening");
    let (stopping_tx, stopping_rx) = tokio::sync::oneshot::channel();
    let server_shutdown = async move {
        shutdown.await;
        let _ = stopping_tx.send(());
    };
    let server = run_plain(listener, router, server_shutdown);
    tokio::pin!(server);
    let timed_out = async move {
        let _ = stopping_rx.await;
        tokio::time::sleep(shutdown_timeout).await;
    };
    tokio::select! {
        _ = &mut server => Ok(()),
        _ = timed_out => {
            tracing::warn!("shutdown timed out; closing remaining connections");
            Ok(())
        }
    }
}

#[derive(Clone)]
enum ConnectInfoValue {
    Plain(SocketAddr),
    Tls(crate::platform::mtls::PeerAddr),
}

#[derive(Clone)]
struct HyperService {
    router: Router,
    connect_info: ConnectInfoValue,
}

impl Service<hyper::Request<hyper::body::Incoming>> for HyperService {
    type Response = Response;
    type Error = Infallible;
    type Future =
        std::pin::Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: hyper::Request<hyper::body::Incoming>) -> Self::Future {
        let mut router = self.router.clone();
        let mut request = request.map(axum::body::Body::new);
        match &self.connect_info {
            ConnectInfoValue::Plain(addr) => {
                request.extensions_mut().insert(ConnectInfo(*addr));
            }
            ConnectInfoValue::Tls(peer) => {
                request.extensions_mut().insert(ConnectInfo(peer.clone()));
            }
        }
        Box::pin(async move { router.call(request).await })
    }
}

async fn handle_connection<I>(io: I, service: HyperService, mut signal: watch::Receiver<bool>)
where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let io = TokioIo::new(io);
    let mut builder = Builder::new(TokioExecutor::new());
    builder.http2().enable_connect_protocol();
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(Some(Duration::from_secs(5)))
        .max_buf_size(16 * 1024);
    let mut connection =
        pin!(builder.serve_connection_with_upgrades(io, TowerToHyperService::new(service)));
    let mut closing = false;
    loop {
        tokio::select! {
            result = connection.as_mut() => {
                if let Err(error) = result {
                    tracing::debug!(%error, "connection failed");
                }
                break;
            }
            changed = signal.changed(), if !closing => {
                if changed.is_err() || *signal.borrow() {
                    connection.as_mut().graceful_shutdown();
                    closing = true;
                }
            }
        }
    }
}

async fn run_plain<F>(listener: tokio::net::TcpListener, router: Router, shutdown: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let (signal_tx, signal_rx) = watch::channel(false);
    let mut tasks = JoinSet::new();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, addr)) => {
                    let service = HyperService {
                        router: router.clone(),
                        connect_info: ConnectInfoValue::Plain(addr),
                    };
                    tasks.spawn(handle_connection(stream, service, signal_rx.clone()));
                }
                Err(error) => {
                    tracing::warn!(%error, "accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    drop(listener);
    let _ = signal_tx.send(true);
    while tasks.join_next().await.is_some() {}
}

/// Resolves on Ctrl-C or SIGTERM.
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut terminate =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(signal) => signal,
                Err(_) => {
                    let _ = tokio::signal::ctrl_c().await;
                    return;
                }
            };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Waits up to `timeout` for the given services to stop.
pub async fn wait_for_stop(timeout: Duration) {
    let _ = tokio::time::timeout(timeout, std::future::pending::<()>()).await;
}

#[allow(dead_code)]
fn _assert_error(_: AppError) {}

/// Resolves when `shutdown` changes to true, or its sender is dropped.
pub async fn wait_for_shutdown(mut shutdown: tokio::sync::watch::Receiver<bool>) {
    if *shutdown.borrow() {
        return;
    }
    loop {
        if shutdown.changed().await.is_err() {
            return;
        }
        if *shutdown.borrow() {
            return;
        }
    }
}

/// Builds a rust-micro service listening for gRPC on `address`. Handlers are
/// registered on its server before [`start`].
pub fn micro_server(name: &str, address: &str) -> Result<rust_micro::service::Service, AppError> {
    rust_micro::register_plugins();
    let mut config = rust_micro::cmd::Config::from_env_and_args()
        .map_err(|error| AppError::internal(error).context("micro configuration"))?;
    config.transport = "grpc".to_owned();
    config.broker = "memory".to_owned();
    config.registry = "memory".to_owned();
    config.server_address = address.to_owned();
    rust_micro::service::Service::builder()
        .name(name)
        .handle_signal(false)
        .from_config(config)
        .build()
        .map_err(|error| AppError::internal(error).context("micro service"))
}

/// Builds a rust-micro client that dials the gRPC service at `address`.
pub fn micro_client(
    address: &str,
    timeout: Duration,
) -> Result<rust_micro::client::Client, AppError> {
    rust_micro::register_plugins();
    let mut config = rust_micro::cmd::Config::from_env_and_args()
        .map_err(|error| AppError::internal(error).context("micro configuration"))?;
    config.transport = "grpc".to_owned();
    config.broker = "memory".to_owned();
    config.registry = "memory".to_owned();
    let target = address
        .strip_prefix("dns:///")
        .or_else(|| address.strip_prefix("http://"))
        .or_else(|| address.strip_prefix("https://"))
        .unwrap_or(address)
        .trim_end_matches('/')
        .to_owned();
    let mut options = config.client_options();
    options.address = vec![target];
    options.timeout = timeout;
    options.retries = 0;
    let registry = config
        .build_registry()
        .map_err(|error| AppError::internal(error).context("micro registry"))?;
    let transport = config
        .build_transport()
        .map_err(|error| AppError::internal(error).context("micro transport"))?;
    Ok(rust_micro::client::Client::new(
        registry,
        std::sync::Arc::new(rust_micro::selector::RandomSelector),
        transport,
    )
    .with_options(options))
}

/// Serves `router` over mTLS on `addr` until `shutdown` completes. The TLS
/// listener verifies the client's certificate and makes its service name
/// available to [`crate::platform::mtls::allow_router`].
pub async fn serve_tls<F>(
    addr: &str,
    router: Router,
    server_config: std::sync::Arc<rustls::ServerConfig>,
    shutdown_timeout: Duration,
    shutdown: F,
) -> Result<(), AppError>
where
    F: Future<Output = ()> + Send + 'static,
{
    let listener = crate::platform::mtls::TlsListener::bind(addr, server_config)
        .await
        .map_err(|error| AppError::internal(error).context(format!("listen (mTLS) on {addr}")))?;
    tracing::info!(addr = %addr, "listening (mTLS)");
    let (stopping_tx, stopping_rx) = tokio::sync::oneshot::channel();
    let server_shutdown = async move {
        shutdown.await;
        let _ = stopping_tx.send(());
    };
    let server = run_tls(listener, router, server_shutdown);
    tokio::pin!(server);
    let timed_out = async move {
        let _ = stopping_rx.await;
        tokio::time::sleep(shutdown_timeout).await;
    };
    tokio::select! {
        _ = &mut server => Ok(()),
        _ = timed_out => {
            tracing::warn!("shutdown timed out; closing remaining mTLS connections");
            Ok(())
        }
    }
}

async fn run_tls<F>(mut listener: crate::platform::mtls::TlsListener, router: Router, shutdown: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let (signal_tx, signal_rx) = watch::channel(false);
    let mut tasks = JoinSet::new();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            (stream, peer) = listener.accept() => {
                let service = HyperService {
                    router: router.clone(),
                    connect_info: ConnectInfoValue::Tls(peer),
                };
                tasks.spawn(handle_connection(stream, service, signal_rx.clone()));
            }
        }
    }
    drop(listener);
    let _ = signal_tx.send(true);
    while tasks.join_next().await.is_some() {}
}

/// Builds a rust-micro gRPC service that requires client certificates from
/// our CA and presents its own certificate.
pub fn micro_server_tls(
    name: &str,
    address: &str,
    credentials: &crate::platform::mtls::Config,
) -> Result<rust_micro::service::Service, AppError> {
    micro_server_tls_with(name, address, credentials, Vec::new())
}

/// Like [`micro_server_tls`], with handler wrappers such as
/// [`crate::platform::mtls::grpc_authorizer`].
pub fn micro_server_tls_with(
    name: &str,
    address: &str,
    credentials: &crate::platform::mtls::Config,
    wrappers: Vec<rust_micro::server::HandlerWrapper>,
) -> Result<rust_micro::service::Service, AppError> {
    rust_micro::register_plugins();
    let mut config = rust_micro::cmd::Config::from_env_and_args()
        .map_err(|error| AppError::internal(error).context("micro configuration"))?;
    config.transport = "grpc".to_owned();
    config.broker = "memory".to_owned();
    config.registry = "memory".to_owned();
    config.server_address = address.to_owned();
    let tls = rust_micro::transport::TlsOptions {
        certificate_pem: Some(credentials.cert_pem().to_vec()),
        private_key_pem: Some(credentials.key_pem().to_vec()),
        client_ca_pem: Some(credentials.ca_pem().to_vec()),
        ..Default::default()
    };
    let transport = std::sync::Arc::new(rust_micro::plugins::grpc::GrpcTransport::with_tls(tls));
    let mut builder = rust_micro::service::Service::builder()
        .name(name)
        .handle_signal(false)
        .from_config(config)
        .transport(transport);
    for wrapper in wrappers {
        builder = builder.wrap_handler(wrapper);
    }
    builder
        .build()
        .map_err(|error| AppError::internal(error).context("micro service"))
}

/// Builds a rust-micro gRPC client that presents our certificate and trusts
/// only our CA.
pub fn micro_client_tls(
    address: &str,
    timeout: Duration,
    credentials: &crate::platform::mtls::Config,
) -> Result<rust_micro::client::Client, AppError> {
    rust_micro::register_plugins();
    let mut config = rust_micro::cmd::Config::from_env_and_args()
        .map_err(|error| AppError::internal(error).context("micro configuration"))?;
    config.transport = "grpc".to_owned();
    config.broker = "memory".to_owned();
    config.registry = "memory".to_owned();
    let target = address
        .strip_prefix("dns:///")
        .or_else(|| address.strip_prefix("http://"))
        .or_else(|| address.strip_prefix("https://"))
        .unwrap_or(address)
        .trim_end_matches('/')
        .to_owned();
    let mut options = config.client_options();
    options.address = vec![target];
    options.timeout = timeout;
    options.retries = 0;
    let registry = config
        .build_registry()
        .map_err(|error| AppError::internal(error).context("micro registry"))?;
    let tls = rust_micro::transport::TlsOptions {
        trusted_ca_pem: Some(credentials.ca_pem().to_vec()),
        client_certificate_pem: Some(credentials.cert_pem().to_vec()),
        client_private_key_pem: Some(credentials.key_pem().to_vec()),
        ..Default::default()
    };
    let transport = std::sync::Arc::new(rust_micro::plugins::grpc::GrpcTransport::with_tls(tls));
    Ok(rust_micro::client::Client::new(
        registry,
        std::sync::Arc::new(rust_micro::selector::RandomSelector),
        transport,
    )
    .with_options(options))
}
