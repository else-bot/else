//! OAuth HTTP for an MCP at a hostname that resolves only to private
//! addresses. rmcp can't widen its address policy for a hostname, so this
//! client applies one itself. Only the MCP's own host reaches a private
//! address, and only the addresses that qualified it, so a later DNS answer
//! can't swap in a public server. Every other host must be public, so a
//! challenge or saved metadata can't steer requests to another private host.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use rmcp::transport::auth::{
    AuthError, OAuthHttpClient, OAuthHttpClientError, OAuthHttpClientFuture,
    OAuthHttpRedirectPolicy, OAuthHttpRequest,
};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_REDIRECTS: usize = 10;

pub(super) struct Pinned {
    follow: reqwest::Client,
    stop: reqwest::Client,
}

impl Pinned {
    pub(super) fn new(host: &str, addresses: &[IpAddr]) -> Result<Self, AuthError> {
        let pinned: Vec<SocketAddr> = addresses.iter().map(|ip| (*ip, 0).into()).collect();
        let build = |redirect| {
            reqwest::Client::builder()
                .timeout(TIMEOUT)
                .redirect(redirect)
                // A proxy would resolve the MCP's host itself, past the pin.
                .no_proxy()
                .resolve_to_addrs(host, &pinned)
                .dns_resolver(Arc::new(Public))
                .build()
                .map_err(|error| AuthError::InternalError(error.to_string()))
        };
        let follow = reqwest::redirect::Policy::custom(|attempt| {
            if !literal_public(attempt.url()) {
                let error = refused_url(attempt.url());
                attempt.error(error)
            } else if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error(format!("OAuth request exceeded {MAX_REDIRECTS} redirects"))
            } else {
                attempt.follow()
            }
        });
        Ok(Self {
            follow: build(follow)?,
            stop: build(reqwest::redirect::Policy::none())?,
        })
    }
}

impl OAuthHttpClient for Pinned {
    fn execute(&self, request: OAuthHttpRequest) -> OAuthHttpClientFuture<'_> {
        Box::pin(async move {
            let client = match request.redirect_policy {
                OAuthHttpRedirectPolicy::Stop => &self.stop,
                _ => &self.follow,
            };
            let request = reqwest::Request::try_from(request.request)?;
            if !literal_public(request.url()) {
                return Err(refused_url(request.url()));
            }
            let response = client.execute(request).await?;
            let mut builder = oauth2::http::Response::builder()
                .status(response.status())
                .version(response.version());
            for (name, value) in response.headers() {
                builder = builder.header(name, value);
            }
            let mut body = Vec::new();
            let mut chunks = response.bytes_stream();
            while let Some(chunk) = chunks.next().await {
                let chunk = chunk?;
                if chunk.len() > MAX_BODY_BYTES - body.len() {
                    return Err(
                        format!("OAuth response body exceeds {MAX_BODY_BYTES} bytes").into(),
                    );
                }
                body.extend_from_slice(&chunk);
            }
            Ok(builder.body(body)?)
        })
    }
}

/// Resolves every host but the pinned one, keeping only public answers.
struct Public;

impl Resolve for Public {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|addr| public(addr.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(format!(
                    "no address of `{host}` is allowed for OAuth requests from this resource"
                )
                .into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// reqwest connects to an IP-literal host without resolving it.
fn literal_public(url: &reqwest::Url) -> bool {
    url.host_str()
        .and_then(|host| host.trim_matches(['[', ']']).parse::<IpAddr>().ok())
        .is_none_or(public)
}

fn refused_url(url: &reqwest::Url) -> OAuthHttpClientError {
    format!("OAuth request to `{url}` rejected: address not allowed for this resource").into()
}

/// Not private, loopback, link-local (cloud metadata), or reserved, as rmcp
/// classifies addresses.
pub(super) fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => embedded_v4(v6).map_or_else(|| public_v6(v6), public_v4),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(else_tailnet::is_private_ip(ip.into())
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || a == 0
        || (a == 198 && matches!(b, 18 | 19)))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let segments = ip.segments();
    !(else_tailnet::is_private_ip(ip.into())
        || ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (segments[0] & 0xffc0) == 0xfe80
        || segments[..2] == [0x2001, 0]
        || segments[..3] == [0x64, 0xff9b, 1])
}

/// The IPv4 address inside an IPv4-mapped, IPv4-compatible, NAT64, or 6to4
/// address, which reaches that IPv4 host.
fn embedded_v4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let [a, b, c, d, e, f, g, h] = ip.segments();
    let low = Ipv4Addr::from((u32::from(g) << 16) | u32::from(h));
    match [a, b, c, d, e, f] {
        [0, 0, 0, 0, 0, 0xffff] | [0x64, 0xff9b, 0, 0, 0, 0] => Some(low),
        [0, 0, 0, 0, 0, 0] if !ip.is_loopback() && !ip.is_unspecified() => Some(low),
        [0x2002, ..] => Some(Ipv4Addr::from((u32::from(b) << 16) | u32::from(c))),
        _ => None,
    }
}
