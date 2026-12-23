//! Mutual TLS between services, and a development certificate authority.
//!
//! Every service has a certificate from our CA with its name in it. Servers
//! require a client certificate from the same CA; clients verify the server's
//! name. Internal routes are only reachable over this channel, by the services
//! allowed to call them.

use std::{
    fs,
    io::{self, Cursor},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::{
    Router,
    extract::{ConnectInfo, Request, State},
    middleware::{Next, from_fn_with_state},
    response::Response,
};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer},
    server::WebPkiClientVerifier,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_rustls::{TlsAcceptor, server::TlsStream};
use x509_parser::extensions::GeneralName;

use crate::platform::{errors::AppError, http::error_response};

/// A peer that connects but never completes the TLS handshake must not hold
/// the listener. Five seconds is ample for an internal service handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Bound the number of handshakes in flight, so half-open peers cannot grow
/// an unbounded set of tasks.
const MAX_HANDSHAKES: usize = 128;

/// A service's credentials: its certificate and key, and the CA every
/// certificate it accepts must come from.
#[derive(Clone)]
pub struct Config {
    cert_pem: Vec<u8>,
    key_pem: Vec<u8>,
    ca_pem: Vec<u8>,
}

/// The peer service's name, extracted from a verified client certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer(pub String);

/// Connection info for a TLS listener: the socket address and, when the
/// client presented a certificate from our CA, the service name in it.
#[derive(Clone, Debug)]
pub struct PeerAddr {
    pub addr: SocketAddr,
    pub peer: Option<String>,
}

#[allow(deprecated)]
fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

impl Config {
    pub fn cert_pem(&self) -> &[u8] {
        &self.cert_pem
    }

    pub fn key_pem(&self) -> &[u8] {
        &self.key_pem
    }

    pub fn ca_pem(&self) -> &[u8] {
        &self.ca_pem
    }

    /// Reads `ca.pem`, `cert.pem`, and `key.pem` from `dir`.
    pub fn load(dir: impl AsRef<Path>) -> Result<Self, AppError> {
        let dir = dir.as_ref();
        let read = |name: &str| {
            let path = dir.join(name);
            fs::read(&path).map_err(|error| {
                AppError::internal(error).context(format!("mtls: {}", path.display()))
            })
        };
        let config = Self {
            cert_pem: read("cert.pem")?,
            key_pem: read("key.pem")?,
            ca_pem: read("ca.pem")?,
        };
        // Fail at startup, not on the first connection.
        config.server_config()?;
        config.client_config("localhost")?;
        Ok(config)
    }

    /// The TLS configuration of an internal API: every client must show a
    /// certificate from our CA. TLS 1.3 only.
    pub fn server_config(&self) -> Result<Arc<ServerConfig>, AppError> {
        let provider = crypto_provider();
        let certs = parse_certs(&self.cert_pem)?;
        let key = parse_key(&self.key_pem)?;
        let roots = Arc::new(root_store(&self.ca_pem)?);
        let verifier = WebPkiClientVerifier::builder_with_provider(roots, provider.clone())
            .build()
            .map_err(|error| AppError::internal(error).context("mtls: client verifier"))?;
        let config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|error| AppError::internal(error).context("mtls: TLS versions"))?
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
            .map_err(|error| AppError::internal(error).context("mtls: server certificate"))?;
        Ok(Arc::new(config))
    }

    /// The TLS configuration for calling `server`: its certificate must come
    /// from our CA, and have its name in it. TLS 1.3 only.
    pub fn client_config(&self, server: &str) -> Result<ClientConfig, AppError> {
        let provider = crypto_provider();
        let certs = parse_certs(&self.cert_pem)?;
        let key = parse_key(&self.key_pem)?;
        let roots = root_store(&self.ca_pem)?;
        let _ = server;
        let config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|error| AppError::internal(error).context("mtls: TLS versions"))?
            .with_root_certificates(roots)
            .with_client_auth_cert(certs, key)
            .map_err(|error| AppError::internal(error).context("mtls: client certificate"))?;
        Ok(config)
    }

    /// An HTTP client for calling `server` at `base_url`: its certificate must
    /// name `server`. When `base_url` points at localhost, the URL host is
    /// rewritten to `server` and resolved to loopback, matching the Go client's
    /// forced server name.
    pub fn reqwest_client_for(
        &self,
        server: &str,
        base_url: &str,
        timeout: Duration,
    ) -> Result<(String, reqwest::Client), AppError> {
        let mut url = reqwest::Url::parse(base_url)
            .map_err(|error| AppError::internal(error).context("mtls: auth URL"))?;
        let ca = reqwest::Certificate::from_pem(&self.ca_pem)
            .map_err(|error| AppError::internal(error).context("mtls: CA certificate"))?;
        let mut identity_pem = self.cert_pem.clone();
        identity_pem.push(b'\n');
        identity_pem.extend_from_slice(&self.key_pem);
        let identity = reqwest::Identity::from_pem(&identity_pem)
            .map_err(|error| AppError::internal(error).context("mtls: client identity"))?;
        let mut builder = reqwest::Client::builder()
            .timeout(timeout)
            .no_proxy()
            .tls_built_in_root_certs(false)
            .add_root_certificate(ca)
            .identity(identity);
        if let Some(host) = url.host_str().map(str::to_owned)
            && matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1")
        {
            let port = url.port_or_known_default().unwrap_or(443);
            let ip = if host == "::1" {
                std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
            } else {
                std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
            };
            let addr = std::net::SocketAddr::new(ip, port);
            url.set_host(Some(server))
                .map_err(|error| AppError::internal(error).context("mtls: auth URL host"))?;
            builder = builder.resolve(server, addr);
        }
        let client = builder
            .build()
            .map_err(|error| AppError::internal(error).context("mtls: HTTP client"))?;
        Ok((url.to_string(), client))
    }
}

fn parse_certs(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, AppError> {
    let mut reader = Cursor::new(pem);
    let certs = rustls_pemfile::certs(&mut reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| AppError::internal(error).context("mtls: parse certificate"))?;
    if certs.is_empty() {
        return Err(AppError::internal(io::Error::other(
            "mtls: no certificate in PEM",
        )));
    }
    Ok(certs)
}

fn parse_key(pem: &[u8]) -> Result<PrivateKeyDer<'static>, AppError> {
    let mut reader = Cursor::new(pem);
    rustls_pemfile::private_key(&mut reader)
        .map_err(|error| AppError::internal(error).context("mtls: parse private key"))?
        .ok_or_else(|| AppError::internal(io::Error::other("mtls: no private key in PEM")))
}

fn root_store(pem: &[u8]) -> Result<RootCertStore, AppError> {
    let certs = parse_certs(pem)?;
    let mut roots = RootCertStore::empty();
    let (added, _) = roots.add_parsable_certificates(certs);
    if added == 0 {
        return Err(AppError::internal(io::Error::other(
            "mtls: no usable CA certificate",
        )));
    }
    Ok(roots)
}

/// Reads the service name from a certificate: the one DNS name in it.
pub fn peer_from_cert(cert: &CertificateDer<'_>) -> Option<String> {
    let (_, parsed) = x509_parser::parse_x509_certificate(cert).ok()?;
    let san = parsed.subject_alternative_name().ok()??;
    let names: Vec<String> = san
        .value
        .general_names
        .iter()
        .filter_map(|name| match name {
            GeneralName::DNSName(dns) => Some((*dns).to_owned()),
            _ => None,
        })
        .collect();
    if names.len() == 1 {
        names.into_iter().next()
    } else {
        None
    }
}

/// Returns the calling service's name stored by [`allow_router`].
pub fn peer_from(request: &Request) -> String {
    request
        .extensions()
        .get::<Peer>()
        .map(|peer| peer.0.clone())
        .unwrap_or_default()
}

/// Protects every route in `router`: only the named services may call it.
/// Requests without a verified certificate, or from another service, get 403.
pub fn allow_router(router: Router, names: &[&str]) -> Router {
    let state = AllowState {
        names: Arc::new(names.iter().map(|name| (*name).to_owned()).collect()),
    };
    router.route_layer(from_fn_with_state(state, allow))
}

#[derive(Clone)]
struct AllowState {
    names: Arc<Vec<String>>,
}

async fn allow(State(state): State<AllowState>, mut request: Request, next: Next) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<PeerAddr>>()
        .and_then(|info| info.0.peer.clone())
        .unwrap_or_default();
    if !state.names.iter().any(|name| name == &peer) {
        tracing::warn!(
            peer = %peer,
            path = %request.uri().path(),
            "caller refused"
        );
        return error_response(
            &AppError::forbidden().detail(format!("{peer:?} may not call this")),
            None,
        );
    }
    request.extensions_mut().insert(Peer(peer.clone()));
    crate::platform::request_context::with_peer(peer, next.run(request)).await
}

struct GrpcAuthorizedHandler {
    inner: Arc<dyn rust_micro::server::Handler>,
    rules: Arc<Vec<(String, Vec<String>)>>,
}

#[rust_micro::async_trait]
impl rust_micro::server::Handler for GrpcAuthorizedHandler {
    fn endpoint(&self) -> &str {
        self.inner.endpoint()
    }

    fn registry_endpoint(&self) -> rust_micro::registry::Endpoint {
        self.inner.registry_endpoint()
    }

    async fn handle(
        &self,
        ctx: rust_micro::Context,
        request: rust_micro::bytes::Bytes,
    ) -> rust_micro::Result<rust_micro::bytes::Bytes> {
        let endpoint = self.inner.endpoint().to_owned();
        let service = endpoint.split('.').next().unwrap_or("");
        let peer = ctx.value("peer").unwrap_or("").to_owned();
        let rule = self
            .rules
            .iter()
            .find(|(name, _)| name == &endpoint)
            .or_else(|| self.rules.iter().find(|(name, _)| name == service));
        let allowed = rule.is_some_and(|(_, peers)| peers.iter().any(|allowed| allowed == &peer));
        if !allowed {
            tracing::warn!(%peer, %endpoint, "grpc caller refused");
            return Err(AppError::forbidden()
                .detail(format!("{peer:?} may not call {endpoint}"))
                .to_micro_error("payments"));
        }
        self.inner.handle(ctx, request).await
    }
}

/// Authorizes rust-micro gRPC endpoints by the calling service's verified
/// certificate name. `rules` maps a full endpoint (like `AuthService.GetUser`),
/// or an endpoint prefix (the part before `.`, like `WalletService`), to the
/// services allowed to call it. A full endpoint rule wins over a prefix rule.
/// Any service not listed is refused.
pub fn grpc_authorizer(rules: &[(&str, &[&str])]) -> rust_micro::server::HandlerWrapper {
    let rules: Arc<Vec<(String, Vec<String>)>> = Arc::new(
        rules
            .iter()
            .map(|(service, peers)| {
                (
                    (*service).to_owned(),
                    peers.iter().map(|peer| (*peer).to_owned()).collect(),
                )
            })
            .collect(),
    );
    Arc::new(move |inner| {
        Arc::new(GrpcAuthorizedHandler {
            inner,
            rules: Arc::clone(&rules),
        }) as Arc<dyn rust_micro::server::Handler>
    })
}

/// A TCP listener that performs the TLS handshake and extracts the client's
/// service name before axum sees the connection.
pub struct TlsListener {
    inner: TcpListener,
    acceptor: TlsAcceptor,
    ready: mpsc::Receiver<(TlsStream<TcpStream>, PeerAddr)>,
    ready_tx: mpsc::Sender<(TlsStream<TcpStream>, PeerAddr)>,
    handshakes: JoinSet<()>,
}

impl TlsListener {
    pub async fn bind(addr: &str, config: Arc<ServerConfig>) -> io::Result<Self> {
        let listener = TcpListener::bind(crate::platform::runtime::bind_address(addr)).await?;
        let (ready_tx, ready) = mpsc::channel(MAX_HANDSHAKES);
        Ok(Self {
            inner: listener,
            acceptor: TlsAcceptor::from(config),
            ready,
            ready_tx,
            handshakes: JoinSet::new(),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    /// Accepts the next completed TLS connection. Handshakes run concurrently
    /// with a bounded timeout, so one stalled peer cannot block other clients.
    pub async fn accept(&mut self) -> (TlsStream<TcpStream>, PeerAddr) {
        loop {
            while let Some(result) = self.handshakes.try_join_next() {
                if let Err(error) = result {
                    tracing::warn!(%error, "tls handshake task failed");
                }
            }
            tokio::select! {
                biased;
                Some(ready) = self.ready.recv() => return ready,
                Some(result) = self.handshakes.join_next(), if !self.handshakes.is_empty() => {
                    if let Err(error) = result {
                        tracing::warn!(%error, "tls handshake task failed");
                    }
                }
                accepted = self.inner.accept(), if self.handshakes.len() < MAX_HANDSHAKES => {
                    let (stream, addr) = match accepted {
                        Ok(accepted) => accepted,
                        Err(error) => {
                            tracing::warn!(%error, "tls accept failed");
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    };
                    let acceptor = self.acceptor.clone();
                    let ready = self.ready_tx.clone();
                    self.handshakes.spawn(async move {
                        match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                            Ok(Ok(tls)) => {
                                let peer = tls
                                    .get_ref()
                                    .1
                                    .peer_certificates()
                                    .and_then(|certs| certs.first())
                                    .and_then(peer_from_cert);
                                let _ = ready.send((tls, PeerAddr { addr, peer })).await;
                            }
                            Ok(Err(error)) => {
                                tracing::warn!(%error, %addr, "tls handshake failed");
                            }
                            Err(_) => {
                                tracing::warn!(%addr, "tls handshake timed out");
                            }
                        }
                    });
                }
            }
        }
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = PeerAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        TlsListener::accept(self).await
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        let addr = TlsListener::local_addr(self)?;
        Ok(PeerAddr { addr, peer: None })
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, TlsListener>>
    for PeerAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, TlsListener>) -> Self {
        stream.remote_addr().clone()
    }
}

/// Certificate authority for development: issues a certificate for each
/// service name, valid for the same time as the CA. The CA key lives only in
/// memory.
pub struct Ca {
    params: rcgen::CertificateParams,
    key: rcgen::KeyPair,
    cert_pem: String,
    not_before: time::OffsetDateTime,
    not_after: time::OffsetDateTime,
}

impl Ca {
    pub fn new(validity: Duration) -> Result<Self, AppError> {
        let now = time::OffsetDateTime::now_utc();
        let not_before = now - time::Duration::minutes(5);
        let not_after = now
            + time::Duration::try_from(validity)
                .map_err(|error| AppError::internal(error).context("devca: validity"))?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new())
            .map_err(|error| AppError::internal(error).context("devca: CA params"))?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "payments development CA");
        params.not_before = not_before;
        params.not_after = not_after;
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
        params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
        let key = rcgen::KeyPair::generate()
            .map_err(|error| AppError::internal(error).context("devca: CA key"))?;
        let cert = params
            .self_signed(&key)
            .map_err(|error| AppError::internal(error).context("devca: CA certificate"))?;
        Ok(Self {
            params,
            key,
            cert_pem: cert.pem(),
            not_before,
            not_after,
        })
    }

    /// Writes `ca.pem`, `cert.pem`, and `key.pem` under `dir/name`.
    pub fn write(&self, dir: impl AsRef<Path>, name: &str) -> Result<(), AppError> {
        let target = dir.as_ref().join(name);
        fs::create_dir_all(&target).map_err(|error| {
            AppError::internal(error).context(format!("devca: create {}", target.display()))
        })?;
        let mut params = rcgen::CertificateParams::new(vec![name.to_owned()])
            .map_err(|error| AppError::internal(error).context("devca: service params"))?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        params.not_before = self.not_before;
        params.not_after = self.not_after;
        params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![
            rcgen::ExtendedKeyUsagePurpose::ServerAuth,
            rcgen::ExtendedKeyUsagePurpose::ClientAuth,
        ];
        let key = rcgen::KeyPair::generate()
            .map_err(|error| AppError::internal(error).context("devca: service key"))?;
        let issuer = rcgen::Issuer::from_params(&self.params, &self.key);
        let cert = params
            .signed_by(&key, &issuer)
            .map_err(|error| AppError::internal(error).context("devca: sign certificate"))?;
        write_file(&target.join("ca.pem"), self.cert_pem.as_bytes(), 0o644)?;
        write_file(&target.join("cert.pem"), cert.pem().as_bytes(), 0o644)?;
        write_file(
            &target.join("key.pem"),
            key.serialize_pem().as_bytes(),
            0o600,
        )?;
        Ok(())
    }
}

fn write_file(path: &PathBuf, contents: &[u8], mode: u32) -> Result<(), AppError> {
    fs::write(path, contents).map_err(|error| {
        AppError::internal(error).context(format!("devca: write {}", path.display()))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| {
            AppError::internal(error).context(format!("devca: permissions {}", path.display()))
        })?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}
