//! Shared rust-micro bootstrap: registry, gRPC transport, services, clients,
//! and JSON handlers with request context and telemetry.

use std::{collections::BTreeMap, future::Future, marker::PhantomData, sync::Arc, time::Duration};

use axum::Router;
use rust_micro::{
    broker::Broker,
    client::Client,
    cmd::Config,
    context::Context,
    errors::Error as MicroError,
    registry::{Node, Registry, Service as ServiceRecord},
    server::{Handler, HandlerWrapper},
    transport::{TlsOptions, Transport},
};
use serde::{Serialize, de::DeserializeOwned};
use tracing::Instrument as _;

use crate::platform::{
    errors::AppError,
    http::{generate_request_id, valid_request_id},
    mtls, request_context,
    telemetry::{self, SpanContext, SpanKind, SpanStatus},
};

/// Reads `MICRO_*` configuration. The broker defaults to memory unless
/// explicitly configured, so services do not start an unused HTTP broker.
pub fn config() -> Result<Config, AppError> {
    rust_micro::register_plugins();
    let mut config = Config::from_env_and_args()
        .map_err(|error| AppError::internal(error).context("micro configuration"))?;
    let broker_configured = std::env::var_os("MICRO_BROKER").is_some()
        || std::env::args().any(|arg| arg == "--broker" || arg.starts_with("--broker="));
    if !broker_configured {
        config.broker = "memory".to_owned();
    }
    Ok(config)
}

/// Builds the configured registry once and shares it across the process.
pub fn registry(config: &Config) -> Result<Arc<dyn Registry>, AppError> {
    config
        .build_registry()
        .map_err(|error| AppError::internal(error).context("micro registry"))
}

/// Builds the configured broker.
pub fn broker(config: &Config, registry: Arc<dyn Registry>) -> Result<Arc<dyn Broker>, AppError> {
    config
        .build_broker_with_registry(registry)
        .map_err(|error| AppError::internal(error).context("micro broker"))
}

fn server_tls(credentials: &mtls::Config) -> TlsOptions {
    TlsOptions {
        certificate_pem: Some(credentials.cert_pem().to_vec()),
        private_key_pem: Some(credentials.key_pem().to_vec()),
        client_ca_pem: Some(credentials.ca_pem().to_vec()),
        ..Default::default()
    }
}

fn client_tls(credentials: &mtls::Config) -> TlsOptions {
    TlsOptions {
        trusted_ca_pem: Some(credentials.ca_pem().to_vec()),
        client_certificate_pem: Some(credentials.cert_pem().to_vec()),
        client_private_key_pem: Some(credentials.key_pem().to_vec()),
        ..Default::default()
    }
}

/// rust-micro gRPC server transport, with mTLS when credentials are given.
pub fn grpc_server_transport(credentials: Option<&mtls::Config>) -> Arc<dyn Transport> {
    match credentials {
        Some(credentials) => Arc::new(rust_micro::plugins::grpc::GrpcTransport::with_tls(
            server_tls(credentials),
        )),
        None => Arc::new(rust_micro::plugins::grpc::GrpcTransport::new()),
    }
}

/// rust-micro gRPC client transport, with mTLS when credentials are given.
///
/// `server_name` is the certificate name expected from the target service,
/// matching Go's `credentials.NewTLS(certs.Client("wallet"))`.
pub fn grpc_client_transport(
    credentials: Option<&mtls::Config>,
    server_name: Option<&str>,
) -> Arc<dyn Transport> {
    match credentials {
        Some(credentials) => {
            let mut tls = client_tls(credentials);
            tls.server_name = server_name.map(str::to_owned);
            Arc::new(rust_micro::plugins::grpc::GrpcTransport::with_tls(tls))
        }
        None => Arc::new(rust_micro::plugins::grpc::GrpcTransport::new()),
    }
}

/// Builds a rust-micro gRPC service registered in `registry`.
pub fn grpc_service(
    config: &Config,
    name: &str,
    version: &str,
    address: &str,
    registry: Arc<dyn Registry>,
    transport: Arc<dyn Transport>,
    wrappers: Vec<HandlerWrapper>,
) -> Result<rust_micro::service::Service, AppError> {
    let mut config = config.clone();
    config.server_address = listen_address(address).0;
    // When no advertise address is configured, the rust-micro server replaces
    // wildcard binds with the local interface IP for registry peers.
    config.transport = "grpc".to_owned();
    let mut builder = rust_micro::service::Service::builder()
        .name(name)
        .version(version)
        .handle_signal(false)
        .registry(registry)
        .transport(transport)
        .from_config(config);
    for wrapper in wrappers {
        builder = builder.wrap_handler(wrapper);
    }
    builder
        .build()
        .map_err(|error| AppError::internal(error).context("micro service"))
}

/// Builds a rust-micro web service for an axum router.
pub fn web_service(
    name: &str,
    version: &str,
    address: &str,
    router: Router,
    registry: Arc<dyn Registry>,
) -> rust_micro::web::Service {
    let (bind, advertise) = listen_address(address);
    let mut service = rust_micro::web::Service::new(name, router)
        .with_registry(registry)
        .with_version(version)
        .with_address(bind);
    if let Some(advertise) = advertise {
        service = service.with_advertise(advertise);
    }
    service
}

/// Splits a listen address into a bind address and an optional advertised
/// address for wildcard sockets.
pub fn listen_address(address: &str) -> (String, Option<String>) {
    if let Some(port) = address.strip_prefix(':') {
        let bind = format!("0.0.0.0:{port}");
        let advertise = (port != "0").then(|| advertised_port(port));
        (bind, advertise)
    } else if let Ok(socket) = address.parse::<std::net::SocketAddr>() {
        let advertise = (socket.ip().is_unspecified() && socket.port() != 0)
            .then(|| advertised_port(&socket.port().to_string()));
        (address.to_owned(), advertise)
    } else {
        (address.to_owned(), None)
    }
}

fn advertised_port(port: &str) -> String {
    let host =
        rust_micro::util::local_ip().unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    std::net::SocketAddr::new(host, port.parse::<u16>().unwrap_or(0)).to_string()
}

/// Builds a rust-micro client that resolves nodes through `registry`.
pub fn grpc_client(
    config: &Config,
    registry: Arc<dyn Registry>,
    transport: Arc<dyn Transport>,
    timeout: Duration,
) -> Client {
    let options = rust_micro::client::Options {
        timeout,
        retries: 0,
        ..config.client_options()
    };
    Client::new(
        registry,
        Arc::new(rust_micro::selector::RandomSelector),
        transport,
    )
    .with_options(options)
}

/// Turns an application error into the rust-micro error envelope.
pub fn app_error(error: AppError, id: &str) -> MicroError {
    error.to_micro_error(id)
}

/// Builds a rust-micro call context carrying the current request id and trace.
pub fn call_context() -> Context {
    let mut ctx = Context::new(rust_micro::util::unique_id(""));
    if let Some(current) = request_context::current() {
        if !current.request_id.is_empty() {
            ctx.set_value("x-request-id", current.request_id);
        }
        if let Some(trace) = current.trace {
            ctx.set_value("traceparent", trace.traceparent());
        }
    }
    ctx
}

/// Builds a JSON rust-micro handler from a stateful async function.
pub fn json_handler<Req, Rsp, F, Fut>(endpoint: &'static str, handler: F) -> Arc<dyn Handler>
where
    Req: DeserializeOwned + Send + 'static,
    Rsp: Serialize + DeserializeOwned + Send + 'static,
    F: Fn(Context, Req) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = rust_micro::Result<Rsp>> + Send + 'static,
{
    Arc::new(JsonHandler {
        endpoint,
        handler,
        marker: PhantomData,
    })
}

struct JsonHandler<Req, Rsp, F> {
    endpoint: &'static str,
    handler: F,
    marker: PhantomData<fn(Req) -> Rsp>,
}

#[rust_micro::async_trait]
impl<Req, Rsp, F, Fut> Handler for JsonHandler<Req, Rsp, F>
where
    Req: DeserializeOwned + Send + 'static,
    Rsp: Serialize + DeserializeOwned + Send + 'static,
    F: Fn(Context, Req) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = rust_micro::Result<Rsp>> + Send + 'static,
{
    fn endpoint(&self) -> &str {
        self.endpoint
    }

    async fn handle(
        &self,
        ctx: Context,
        request: rust_micro::bytes::Bytes,
    ) -> rust_micro::Result<rust_micro::bytes::Bytes> {
        let request: Req = rust_micro::codec::json::decode(&request)?;
        let response = (self.handler)(ctx, request).await?;
        rust_micro::codec::json::encode(&response)
    }

    fn registry_endpoint(&self) -> rust_micro::registry::Endpoint {
        rust_micro::registry::Endpoint {
            name: self.endpoint.to_owned(),
            request: Some(rust_micro::registry::schema_value_of::<Req>()),
            response: Some(rust_micro::registry::schema_value_of::<Rsp>()),
            metadata: BTreeMap::new(),
        }
    }
}

/// Handler wrapper that turns rust-micro metadata into a request context and
/// records a server span, mirroring the HTTP observability middleware.
pub fn context_wrapper() -> HandlerWrapper {
    Arc::new(|inner| Arc::new(ContextHandler { inner }))
}

struct ContextHandler {
    inner: Arc<dyn Handler>,
}

#[rust_micro::async_trait]
impl Handler for ContextHandler {
    fn endpoint(&self) -> &str {
        self.inner.endpoint()
    }

    async fn handle(
        &self,
        ctx: Context,
        request: rust_micro::bytes::Bytes,
    ) -> rust_micro::Result<rust_micro::bytes::Bytes> {
        let sent = ctx.value("x-request-id").unwrap_or("");
        let request_id = if valid_request_id(sent) {
            sent.to_owned()
        } else if !ctx.id().is_empty() {
            ctx.id().to_owned()
        } else {
            generate_request_id()
        };
        let parent = ctx
            .value("traceparent")
            .and_then(SpanContext::parse)
            .or_else(|| {
                let trace_id = ctx.value("Micro-Trace-Id")?;
                let span_id = ctx.value("Micro-Span-Id")?;
                SpanContext::parse(&format!("00-{trace_id}-{span_id}-01"))
            });
        let peer = ctx.value("peer").unwrap_or("").to_owned();
        let context = request_context::from_trace(parent, request_id, peer);
        ctx.set_response_value("x-request-id", context.request_id.clone());
        let trace = context
            .trace
            .clone()
            .unwrap_or_else(|| SpanContext::new(telemetry::should_sample()));
        let method = self.inner.endpoint().to_owned();
        let mut span = telemetry::Span::start(
            method.clone(),
            SpanKind::Server,
            &trace,
            context.parent_span_id,
        )
        .attribute("rpc.system", "rust-micro")
        .attribute("rpc.method", method);
        if !context.peer.is_empty() {
            span.set_attribute("peer.service", context.peer.clone());
        }
        let trace_id = trace.trace_id_hex();
        let log_span = tracing::info_span!(
            "rpc",
            request_id = %context.request_id,
            trace_id = %trace_id
        );
        let result = request_context::scope(
            context,
            self.inner.handle(ctx, request).instrument(log_span),
        )
        .await;
        match &result {
            Ok(_) => span.set_status(SpanStatus::Ok),
            Err(error) => {
                span.set_attribute("rpc.grpc.status_code", error.code.to_string());
                span.set_status(SpanStatus::Error(error.detail.clone()));
            }
        }
        span.finish();
        result
    }

    fn registry_endpoint(&self) -> rust_micro::registry::Endpoint {
        self.inner.registry_endpoint()
    }
}

/// Registry wrapper that falls back to fixed addresses when discovery has no
/// record for a service yet.
#[derive(Clone)]
pub struct FallbackRegistry {
    inner: Arc<dyn Registry>,
    fallback: Arc<Vec<(String, String)>>,
}

impl FallbackRegistry {
    pub fn new(
        inner: Arc<dyn Registry>,
        fallback: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        Self {
            inner,
            fallback: Arc::new(fallback.into_iter().collect()),
        }
    }

    fn fallback_service(&self, name: &str) -> Option<ServiceRecord> {
        let (_, address) = self.fallback.iter().find(|(service, _)| service == name)?;
        let address = normalize_address(address);
        Some(ServiceRecord {
            name: name.to_owned(),
            version: "latest".to_owned(),
            metadata: BTreeMap::from([("registry".to_owned(), "fallback".to_owned())]),
            endpoints: Vec::new(),
            nodes: vec![Node {
                id: format!("{name}-direct"),
                address,
                metadata: BTreeMap::new(),
            }],
        })
    }
}

fn normalize_address(address: &str) -> String {
    address
        .strip_prefix("dns:///")
        .or_else(|| address.strip_prefix("http://"))
        .or_else(|| address.strip_prefix("https://"))
        .unwrap_or(address)
        .trim_end_matches('/')
        .to_owned()
}

#[rust_micro::async_trait]
impl Registry for FallbackRegistry {
    async fn init(&self) -> rust_micro::Result<()> {
        self.inner.init().await
    }

    async fn register(
        &self,
        service: ServiceRecord,
        opts: rust_micro::registry::RegisterOptions,
    ) -> rust_micro::Result<()> {
        self.inner.register(service, opts).await
    }

    async fn deregister(&self, service: ServiceRecord) -> rust_micro::Result<()> {
        self.inner.deregister(service).await
    }

    async fn get_service(&self, name: &str) -> rust_micro::Result<ServiceRecord> {
        match self.inner.get_service(name).await {
            Ok(service) if !service.nodes.is_empty() => Ok(service),
            Ok(_) => self.fallback_service(name).ok_or_else(|| {
                MicroError::not_found(
                    "go.micro.registry.fallback",
                    format!("service {name} has no nodes"),
                )
            }),
            Err(error) => self.fallback_service(name).ok_or(error),
        }
    }

    async fn get_services(&self, name: &str) -> rust_micro::Result<Vec<ServiceRecord>> {
        match self.inner.get_services(name).await {
            Ok(services) if services.iter().any(|service| !service.nodes.is_empty()) => {
                Ok(services)
            }
            Ok(_) => self
                .fallback_service(name)
                .map(|service| vec![service])
                .ok_or_else(|| {
                    MicroError::not_found(
                        "go.micro.registry.fallback",
                        format!("service {name} has no nodes"),
                    )
                }),
            Err(error) => self
                .fallback_service(name)
                .map(|service| vec![service])
                .ok_or(error),
        }
    }

    async fn list_services(&self) -> rust_micro::Result<Vec<ServiceRecord>> {
        self.inner.list_services().await
    }

    async fn watch(
        &self,
        opts: rust_micro::registry::WatchOptions,
    ) -> rust_micro::Result<Box<dyn rust_micro::registry::Watcher>> {
        self.inner.watch(opts).await
    }

    fn string(&self) -> String {
        self.inner.string()
    }
}

/// A simple HTTP target resolved from a registry, with a configured fallback.
pub async fn resolve_http_base(
    registry: &dyn Registry,
    service: &str,
    fallback: Option<&url::Url>,
) -> Option<String> {
    if let Ok(found) = registry.get_service(service).await
        && let Some(node) = found.nodes.first()
    {
        let address = node.address.trim();
        if !address.is_empty() {
            if address.starts_with("http://") || address.starts_with("https://") {
                return Some(address.trim_end_matches('/').to_owned());
            }
            return Some(format!("http://{}", address.trim_end_matches('/')));
        }
    }
    fallback.map(|url| url.as_str().trim_end_matches('/').to_owned())
}
