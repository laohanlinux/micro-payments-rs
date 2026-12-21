//! Rust-native async runtime profiling with tokio-console.
//!
//! Tokio-console records task polls, wakeups, and async operation timings.
//! It is on by default on an ephemeral loopback port so the task trace
//! endpoint works out of the box; set `TOKIO_CONSOLE_BIND` to choose an
//! address, or `TOKIO_CONSOLE_ENABLE=0` to turn it off.
//!
//! CPU profiling uses pprof-rs on demand and returns gzip-compressed pprof
//! protobuf, compatible with `go tool pprof` and `pprof`.

use std::{
    io::Write as _,
    net::{Ipv4Addr, SocketAddr, ToSocketAddrs},
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use console_subscriber::{ConsoleLayer, Server};
use pprof::protos::Message as _;

use crate::platform::{
    config::{parse_bool, parse_duration},
    errors::{AppError, ErrorCode},
};

mod trace;
pub use trace::task_trace;

const CPU_PROFILE_FREQUENCY: i32 = 100;

static CONSOLE_ADDR: OnceLock<String> = OnceLock::new();
static CPU_PROFILE_RUNNING: AtomicBool = AtomicBool::new(false);

/// The address tokio-console is serving on, when it is enabled.
pub fn tokio_console_addr() -> Option<&'static str> {
    CONSOLE_ADDR.get().map(String::as_str)
}

/// Builds the tokio-console tracing layer and starts its gRPC server when
/// enabled by the environment. Returns `None` when profiling is off.
pub fn console_layer() -> Option<ConsoleLayer> {
    let config = match ConsoleConfig::from_env() {
        Ok(Some(config)) => config,
        Ok(None) => return None,
        Err(error) => {
            eprintln!("tokio-console: {error}; disabled");
            return None;
        }
    };
    let mut builder = console_subscriber::Builder::default().server_addr(config.addr);
    if let Some(retention) = config.retention {
        builder = builder.retention(retention);
    }
    if let Some(interval) = config.publish_interval {
        builder = builder.publish_interval(interval);
    }
    if let Some(path) = config.record_path {
        builder = builder.recording_path(path);
    }
    if let Some(capacity) = config.event_buffer_capacity {
        builder = builder.event_buffer_capacity(capacity);
    }
    let (layer, server) = builder.build();
    let _ = CONSOLE_ADDR.set(config.addr.to_string());
    spawn_server(server, config.addr);
    Some(layer)
}

fn spawn_server(server: Server, addr: SocketAddr) {
    let spawned = std::thread::Builder::new()
        .name("tokio-console".to_owned())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("tokio-console: start runtime: {error}");
                    return;
                }
            };
            runtime.block_on(async move {
                if let Err(error) = server.serve().await {
                    eprintln!("tokio-console: serve on {addr}: {error}");
                }
            });
        });
    if let Err(error) = spawned {
        eprintln!("tokio-console: start thread: {error}");
    }
}

struct CpuProfileGuard;

impl Drop for CpuProfileGuard {
    fn drop(&mut self) {
        CPU_PROFILE_RUNNING.store(false, Ordering::Release);
    }
}

fn try_cpu_profile() -> Option<CpuProfileGuard> {
    CPU_PROFILE_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()
        .map(|_| CpuProfileGuard)
}

/// Captures a CPU profile for `seconds`, returning gzip-compressed pprof
/// protobuf. Only one profile runs at a time; a concurrent request gets a
/// conflict error.
pub async fn cpu_profile(seconds: u64) -> Result<Vec<u8>, AppError> {
    let guard = try_cpu_profile()
        .ok_or_else(|| AppError::new(ErrorCode::Conflict, "cpu profiling is already in use"))?;
    match tokio::task::spawn_blocking(move || {
        let _guard = guard;
        collect_cpu_profile(seconds)
    })
    .await
    {
        Ok(result) => result,
        Err(error) => Err(AppError::internal(error).context("cpu profile task")),
    }
}

fn collect_cpu_profile(seconds: u64) -> Result<Vec<u8>, AppError> {
    let guard = pprof::ProfilerGuardBuilder::default()
        .frequency(CPU_PROFILE_FREQUENCY)
        .blocklist(&["libc", "libgcc", "pthread", "vdso"])
        .build()
        .map_err(|error| AppError::internal(error).context("start CPU profiler"))?;
    std::thread::sleep(Duration::from_secs(seconds));
    let report = guard
        .report()
        .build()
        .map_err(|error| AppError::internal(error).context("build CPU profile"))?;
    drop(guard);
    let profile = report
        .pprof()
        .map_err(|error| AppError::internal(error).context("encode CPU profile"))?;
    let encoded = profile.encode_to_vec();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(&encoded)
        .map_err(|error| AppError::internal(error).context("compress CPU profile"))?;
    encoder
        .finish()
        .map_err(|error| AppError::internal(error).context("compress CPU profile"))
}

#[derive(Debug, PartialEq, Eq)]
struct ConsoleConfig {
    addr: SocketAddr,
    retention: Option<Duration>,
    publish_interval: Option<Duration>,
    record_path: Option<PathBuf>,
    event_buffer_capacity: Option<usize>,
}

impl ConsoleConfig {
    fn from_env() -> Result<Option<Self>, String> {
        let enabled =
            env_value("TOKIO_CONSOLE_ENABLE").or_else(|| env_value("TOKIO_CONSOLE_ENABLED"));
        Self::from_values(
            enabled.as_deref(),
            env_value("TOKIO_CONSOLE_BIND").as_deref(),
            env_value("TOKIO_CONSOLE_RETENTION").as_deref(),
            env_value("TOKIO_CONSOLE_PUBLISH_INTERVAL").as_deref(),
            env_value("TOKIO_CONSOLE_RECORD_PATH").as_deref(),
            env_value("TOKIO_CONSOLE_BUFFER_CAPACITY").as_deref(),
        )
    }

    fn from_values(
        enabled: Option<&str>,
        bind: Option<&str>,
        retention: Option<&str>,
        publish_interval: Option<&str>,
        record_path: Option<&str>,
        buffer_capacity: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let enabled = match enabled {
            Some(value) => parse_bool(value.trim())
                .map_err(|_| format!("invalid TOKIO_CONSOLE_ENABLE {value:?}"))?,
            None => true,
        };
        if !enabled {
            return Ok(None);
        }
        let addr = match bind {
            Some(raw) => parse_bind(raw)?,
            None => free_loopback_addr()?,
        };
        let retention = retention
            .map(parse_duration_env("TOKIO_CONSOLE_RETENTION"))
            .transpose()?;
        let publish_interval = publish_interval
            .map(parse_duration_env("TOKIO_CONSOLE_PUBLISH_INTERVAL"))
            .transpose()?;
        let event_buffer_capacity = buffer_capacity
            .map(|value| {
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| format!("invalid TOKIO_CONSOLE_BUFFER_CAPACITY {value:?}"))
            })
            .transpose()?;
        Ok(Some(Self {
            addr,
            retention,
            publish_interval,
            record_path: record_path.map(PathBuf::from),
            event_buffer_capacity,
        }))
    }
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn parse_duration_env(name: &str) -> impl Fn(&str) -> Result<Duration, String> + '_ {
    move |value| parse_duration(value.trim()).map_err(|_| format!("invalid {name} {value:?}"))
}

fn free_loopback_addr() -> Result<SocketAddr, String> {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|error| format!("bind tokio-console loopback port: {error}"))?;
    listener
        .local_addr()
        .map_err(|error| format!("read tokio-console loopback port: {error}"))
}

fn parse_bind(raw: &str) -> Result<SocketAddr, String> {
    let raw = raw.trim();
    if let Ok(addr) = raw.parse::<SocketAddr>() {
        return Ok(addr);
    }
    raw.to_socket_addrs()
        .map_err(|error| format!("invalid TOKIO_CONSOLE_BIND {raw:?}: {error}"))?
        .next()
        .ok_or_else(|| format!("TOKIO_CONSOLE_BIND {raw:?} did not resolve"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_is_enabled_by_default_and_can_be_disabled() {
        let config = ConsoleConfig::from_values(None, None, None, None, None, None)
            .unwrap()
            .unwrap();
        assert!(config.addr.ip().is_loopback());
        assert_ne!(config.addr.port(), 0);
        assert_eq!(
            ConsoleConfig::from_values(Some("false"), None, None, None, None, None).unwrap(),
            None
        );
    }

    #[test]
    fn console_enable_uses_an_ephemeral_loopback_address() {
        let config = ConsoleConfig::from_values(Some("1"), None, None, None, None, None)
            .unwrap()
            .unwrap();
        assert!(config.addr.ip().is_loopback());
        assert_ne!(config.addr.port(), 0);
    }

    #[test]
    fn console_bind_enables_and_parses_tunables() {
        let config = ConsoleConfig::from_values(
            None,
            Some("127.0.0.1:7777"),
            Some("30m"),
            Some("500ms"),
            Some("/tmp/console.rec"),
            Some("2048"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(config.addr, "127.0.0.1:7777".parse().unwrap());
        assert_eq!(config.retention, Some(Duration::from_secs(30 * 60)));
        assert_eq!(config.publish_interval, Some(Duration::from_millis(500)));
        assert_eq!(config.record_path, Some(PathBuf::from("/tmp/console.rec")));
        assert_eq!(config.event_buffer_capacity, Some(2048));
    }

    #[test]
    fn console_rejects_bad_values() {
        assert!(ConsoleConfig::from_values(Some("maybe"), None, None, None, None, None).is_err());
        assert!(
            ConsoleConfig::from_values(None, Some("not an address"), None, None, None, None)
                .is_err()
        );
        assert!(
            ConsoleConfig::from_values(Some("1"), None, Some("soon"), None, None, None).is_err()
        );
    }
}
