//! The client address used for rate limits (seder-dcf).
//!
//! Forwarded headers are client-controlled. They count only when the TCP peer is
//! one of the proxies listed in `TRUSTED_PROXIES`; otherwise the peer address is used.

use std::{
    net::{IpAddr, SocketAddr},
    sync::OnceLock,
};

use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::{request::Parts, HeaderMap},
};

/// The TCP peer, if the server recorded one. Absent in in-process tests.
pub struct Peer(pub Option<SocketAddr>);

impl<S: Send + Sync> FromRequestParts<S> for Peer {
    type Rejection = std::convert::Infallible;

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the framework requires async here"
    )]
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Peer(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|info| info.0),
        ))
    }
}

static TRUSTED: OnceLock<Vec<IpAddr>> = OnceLock::new();

/// Parses `TRUSTED_PROXIES`: comma-separated IP addresses.
pub fn parse_trusted(value: &str) -> Result<Vec<IpAddr>, String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| {
            item.parse::<IpAddr>()
                .map_err(|_| format!("TRUSTED_PROXIES entry '{item}' is not an IP address"))
        })
        .collect()
}

/// Sets the trusted proxies once, at startup.
pub fn set_trusted(proxies: Vec<IpAddr>) {
    let _ = TRUSTED.set(proxies);
}

/// The address to limit by, from the trusted list set at startup.
pub fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    client_ip_with(headers, peer, TRUSTED.get().map_or(&[][..], Vec::as_slice))
}

pub fn client_ip_with(headers: &HeaderMap, peer: Option<SocketAddr>, trusted: &[IpAddr]) -> String {
    let peer_ip = peer.map(|address| address.ip());
    let from_trusted_proxy = peer_ip.is_some_and(|ip| trusted.contains(&ip));
    if from_trusted_proxy {
        if let Some(forwarded) = forwarded_address(headers) {
            return forwarded.to_string();
        }
    }
    peer_ip.map_or_else(|| "unknown".to_string(), |ip| ip.to_string())
}

/// The client as the nearest trusted proxy reported it.
fn forwarded_address(headers: &HeaderMap) -> Option<IpAddr> {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    header("x-forwarded-for")
        .and_then(|raw| raw.split(',').next())
        .or_else(|| header("x-real-ip"))
        .and_then(|raw| raw.trim().parse::<IpAddr>().ok())
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn forwarded_headers_are_ignored_unless_the_peer_is_trusted() {
        let proxy: IpAddr = "10.0.0.5".parse().unwrap();
        let forged = headers(&[("x-forwarded-for", "203.0.113.9")]);
        let peer: SocketAddr = "198.51.100.7:4000".parse().unwrap();
        assert_eq!(client_ip_with(&forged, Some(peer), &[]), "198.51.100.7");
        assert_eq!(
            client_ip_with(&forged, Some(peer), &[proxy]),
            "198.51.100.7"
        );

        let behind_proxy: SocketAddr = "10.0.0.5:4000".parse().unwrap();
        assert_eq!(
            client_ip_with(&forged, Some(behind_proxy), &[proxy]),
            "203.0.113.9"
        );
        let real = headers(&[("x-real-ip", "203.0.113.10")]);
        assert_eq!(
            client_ip_with(&real, Some(behind_proxy), &[proxy]),
            "203.0.113.10"
        );
        // A trusted proxy that sends no usable header still yields its own address.
        assert_eq!(
            client_ip_with(&HeaderMap::new(), Some(behind_proxy), &[proxy]),
            "10.0.0.5"
        );
    }

    #[test]
    fn parses_the_trusted_list_strictly() {
        assert_eq!(
            parse_trusted("10.0.0.5, ::1").unwrap(),
            vec![
                "10.0.0.5".parse::<IpAddr>().unwrap(),
                "::1".parse().unwrap()
            ]
        );
        assert!(parse_trusted("10.0.0.0/8").is_err());
        assert_eq!(parse_trusted("").unwrap(), Vec::<IpAddr>::new());
    }
}
