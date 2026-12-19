//! The HTTP client webhook deliveries go out with, and the URL rules.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use reqwest::{
    Url,
    dns::{Addrs, Name, Resolve, Resolving},
};

/// Says what's wrong with an endpoint's URL, if anything. In production, it
/// must be https, and can't name an address in our network.
pub fn check_url(raw: &str, production: bool) -> Result<(), String> {
    let url = Url::parse(raw).map_err(|_| "must be an absolute http or https URL".to_owned())?;
    if url.host_str().is_none() || (url.scheme() != "https" && url.scheme() != "http") {
        return Err("must be an absolute http or https URL".to_owned());
    }
    if production && url.scheme() != "https" {
        return Err("must be https".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not contain a username or password".to_owned());
    }
    match url.host() {
        Some(url::Host::Ipv4(address)) => check_addr(IpAddr::V4(address), production),
        Some(url::Host::Ipv6(address)) => check_addr(IpAddr::V6(address), production),
        _ => Ok(()), // a name: the resolver checks what it resolves to, every time
    }
}

/// Refuses addresses a webhook must never reach: link-local ones, like the
/// cloud's metadata service, 169.254.169.254, always. Loopback and private
/// ones, our own network, in production.
pub fn check_addr(ip: IpAddr, production: bool) -> Result<(), String> {
    let ip = unmap(ip);
    let forbidden = match ip {
        IpAddr::V4(address) => {
            address.is_unspecified()
                || address.is_link_local()
                || address.is_multicast()
                || (production && (address.is_loopback() || address.is_private()))
        }
        IpAddr::V6(address) => {
            address.is_unspecified()
                || is_ipv6_link_local(address)
                || address.is_multicast()
                || (production && (address.is_loopback() || is_ipv6_unique_local(address)))
        }
    };
    if forbidden {
        Err(format!("must not point at {ip}, an internal address"))
    } else {
        Ok(())
    }
}

fn unmap(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(address) => match address.to_ipv4_mapped() {
            Some(address) => IpAddr::V4(address),
            None => IpAddr::V6(address),
        },
        other => other,
    }
}

fn is_ipv6_link_local(address: Ipv6Addr) -> bool {
    (address.segments()[0] & 0xffc0) == 0xfe80
}

fn is_ipv6_unique_local(address: Ipv6Addr) -> bool {
    (address.segments()[0] & 0xfe00) == 0xfc00
}

#[allow(dead_code)]
fn _assert_v4(_: Ipv4Addr, _: SocketAddr) {}

struct SafeResolver {
    production: bool,
}

impl Resolve for SafeResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let production = self.production;
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let resolved = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
            let mut addresses = Vec::new();
            for address in resolved {
                if let Err(error) = check_addr(address.ip(), production) {
                    return Err(Box::new(std::io::Error::other(error))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
                addresses.push(address);
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

/// Returns the client deliveries go out with. Its resolver checks the address
/// it actually connects to, after DNS.
pub fn new_client(production: bool) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(5))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(10)
        .dns_resolver(Arc::new(SafeResolver { production }))
        .build()
        .expect("the HTTP client configuration is valid")
}
