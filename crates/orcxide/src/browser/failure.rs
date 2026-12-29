//! What is said of a page that did not load: what went wrong, whether it is worth another try by itself, and the
//! certificate warnings that can be passed.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/shared/browser/navigation/browser-load-failure.ts`, `browser-url.ts` (`isWildcardBindHost`),
//! `src/shared/browser/certificate-trust/browser-certificate-errors.ts`, `browser-certificate-failure-match.ts` and
//! `src/shared/remote-runtime/pairing/remote-pairing-address.ts` (`classifyRemotePairingHostname`).
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::net::{Ipv4Addr, Ipv6Addr};

use serde_json::json;
use url::{Host, Url};

use super::Session;

/// The error page of the browser, asked what it says: its error and whether its warning can be passed.
const ERROR_PAGE: &str = r"(() => {
  if (location.protocol !== 'chrome-error:') return null;
  const code = document.querySelector('.error-code, #error-code')?.textContent?.trim() ?? '';
  const proceed = !!document.getElementById('proceed-link') && typeof certificateErrorPageController === 'object'
    && typeof loadTimeData === 'object' && loadTimeData.getBoolean('overridable');
  return { code, proceed };
})()";

/// What "proceed" of the warning of the browser does: it keeps its own exception for the certificate.
const PROCEED: &str = r"(() => {
  if (typeof certificateErrorPageController !== 'object') return false;
  certificateErrorPageController.proceed();
  return true;
})()";

/// A page that did not load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The name the browser has for the error, as `ERR_CONNECTION_REFUSED`; empty for one without a name.
    pub error: String,
    /// The browser lets its warning about the certificate be passed.
    pub can_proceed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Refused by a host that a developer runs.
    NotRunning,
    Refused,
    Dns,
    Offline,
    Timeout,
    Reset,
    /// The SSH host that the page goes through is not connected.
    RouteDown,
    Blocked,
    /// The certificate is not to be trusted.
    Certificate,
    Other,
}

/// How a failure can end without the person doing anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Try again, waiting longer each time.
    Poll,
    /// Try again once the network is back.
    Online,
}

/// What a certificate is refused for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Name,
    Date,
    Authority,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    pub kind: Kind,
    /// `hostname:port` as the page was asked for, or none when the address has none.
    pub host: Option<String>,
    pub recovery: Option<Recovery>,
}

/// The name of the error in what the error page says; none for what is no failure to load, as `HTTP ERROR 404`.
fn error_name(said: &str) -> Option<String> {
    let name = said.strip_prefix("net::").unwrap_or(said);
    if name.starts_with("DNS_PROBE_") {
        // What the page says once it has asked the resolver again.
        let offline = name == "DNS_PROBE_FINISHED_NO_INTERNET";
        return Some(
            if offline {
                "ERR_INTERNET_DISCONNECTED"
            } else {
                "ERR_NAME_NOT_RESOLVED"
            }
            .to_owned(),
        );
    }
    (name.starts_with("ERR_") || name.is_empty()).then(|| name.to_owned())
}

/// Why a certificate is refused; none for another error.
pub fn refusal(error: &str) -> Option<Refusal> {
    match error {
        "ERR_CERT_COMMON_NAME_INVALID" => Some(Refusal::Name),
        "ERR_CERT_DATE_INVALID" => Some(Refusal::Date),
        "ERR_CERT_AUTHORITY_INVALID" => Some(Refusal::Authority),
        _ => error
            .starts_with("ERR_CERT_")
            .then_some(Refusal::Unverified),
    }
}

fn is_private(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    // The last is the range of a tailnet.
    address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || (first == 100 && (64..128).contains(&second))
}

fn is_private_v6(address: Ipv6Addr) -> bool {
    address.to_ipv4_mapped().map_or_else(
        || address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local(),
        is_private,
    )
}

/// The host of `url` with its port, and whether a developer runs it: this machine, the network around it, the tailnet,
/// or a name only for development.
fn read_host(url: &str) -> (Option<String>, bool) {
    let Ok(url) = Url::parse(url) else {
        return (None, false);
    };
    let dev = match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            let ends = [
                ".localhost",
                ".local",
                ".test",
                ".internal",
                ".lan",
                ".ts.net",
            ];
            // A name of one word is one of the network around.
            name == "localhost" || !name.contains('.') || ends.iter().any(|end| name.ends_with(end))
        }
        Some(Host::Ipv4(address)) => address.is_unspecified() || is_private(address),
        Some(Host::Ipv6(address)) => address.is_unspecified() || is_private_v6(address),
        None => return (None, false),
    };
    let host = url.host_str().unwrap_or_default();
    let host = url
        .port()
        .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
    (Some(host), dev)
}

/// What the failure `error` of the page at `url` is. `route` says, for a page that goes through an SSH host, whether
/// that host is connected.
pub fn describe(error: &str, url: &str, route: Option<bool>) -> Description {
    let (host, dev) = read_host(url);
    let proxy = matches!(
        error,
        "ERR_SOCKS_CONNECTION_FAILED"
            | "ERR_SOCKS_CONNECTION_HOST_UNREACHABLE"
            | "ERR_PROXY_CONNECTION_FAILED"
    );
    let kind = match error {
        "ERR_CONNECTION_REFUSED" if dev => Kind::NotRunning,
        "ERR_CONNECTION_REFUSED" => Kind::Refused,
        "ERR_INTERNET_DISCONNECTED" => Kind::Offline,
        "ERR_BLOCKED_BY_CLIENT" => Kind::Blocked,
        "ERR_NAME_NOT_RESOLVED" | "ERR_NAME_RESOLUTION_FAILED" => Kind::Dns,
        "ERR_TIMED_OUT" | "ERR_CONNECTION_TIMED_OUT" => Kind::Timeout,
        "ERR_CONNECTION_CLOSED"
        | "ERR_CONNECTION_RESET"
        | "ERR_CONNECTION_ABORTED"
        | "ERR_EMPTY_RESPONSE" => Kind::Reset,
        // Every failure of the tunnel is one of these: only the state of the host tells them apart.
        _ if proxy && route == Some(false) => Kind::RouteDown,
        _ if proxy && route == Some(true) && dev => Kind::NotRunning,
        _ if refusal(error).is_some() => Kind::Certificate,
        _ => Kind::Other,
    };
    // Loading again cannot mend a certificate, a page that is blocked or an answer of the server.
    let retryable = proxy
        || matches!(
            error,
            "ERR_NETWORK_CHANGED" | "ERR_CONNECTION_FAILED" | "ERR_ADDRESS_UNREACHABLE"
        )
        || matches!(error, "ERR_CONNECTION_REFUSED")
        || matches!(kind, Kind::Dns | Kind::Timeout | Kind::Reset);
    let recovery = if kind == Kind::Offline {
        Some(Recovery::Online)
    } else {
        (retryable && (dev || matches!(kind, Kind::Refused | Kind::RouteDown)))
            .then_some(Recovery::Poll)
    };
    Description {
        kind,
        host,
        recovery,
    }
}

impl Session {
    /// What the page says when it did not load; none for a page that did.
    pub fn failure(&mut self) -> Result<Option<Failure>, String> {
        match self.evaluate(ERROR_PAGE) {
            Ok(said) => Ok(failure_of(&said)),
            // While one document gives way to another there is none to ask.
            Err(error) if error.starts_with("Runtime.evaluate:") => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Pass the warning about the certificate of the page. Whether there was one to pass.
    pub fn proceed(&mut self) -> Result<bool, String> {
        let done = self.call(
            "Runtime.evaluate",
            &json!({ "expression": PROCEED, "returnByValue": true }),
        )?;
        Ok(done["result"]["value"] == true)
    }
}

/// What [`ERROR_PAGE`] answered.
pub(super) fn failure_of(said: &serde_json::Value) -> Option<Failure> {
    Some(Failure {
        error: error_name(said["code"].as_str()?)?,
        can_proceed: said["proceed"] == true,
    })
}

/// The request for [`ERROR_PAGE`], for a connection that does not wait for its answers.
pub(super) fn question() -> serde_json::Value {
    json!({ "expression": ERROR_PAGE, "returnByValue": true })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(error: &str, url: &str, route: Option<bool>) -> (Kind, Option<Recovery>) {
        let described = describe(error, url, route);
        (described.kind, described.recovery)
    }

    #[test]
    fn a_failure_is_named_from_its_error_and_its_host() {
        let refused = "ERR_CONNECTION_REFUSED";
        for dev in [
            "http://localhost:3000/a",
            "http://127.0.0.2/",
            "http://[::1]:80/",
            "http://10.1.2.3/",
            "http://100.100.0.1/",
            "http://0.0.0.0:5173/",
            "http://box.lan/",
        ] {
            let expected = (Kind::NotRunning, Some(Recovery::Poll));
            assert_eq!(kind(refused, dev, None), expected, "{dev}");
        }
        let public = "https://example.com/";
        assert_eq!(
            kind(refused, public, None),
            (Kind::Refused, Some(Recovery::Poll))
        );
        assert_eq!(
            kind("ERR_NAME_NOT_RESOLVED", public, None),
            (Kind::Dns, None)
        );
        assert_eq!(
            kind("ERR_INTERNET_DISCONNECTED", public, None),
            (Kind::Offline, Some(Recovery::Online))
        );
        assert_eq!(
            kind("ERR_CERT_DATE_INVALID", "https://localhost/", None),
            (Kind::Certificate, None)
        );
        let tunnel = "ERR_SOCKS_CONNECTION_FAILED";
        assert_eq!(
            kind(tunnel, public, Some(false)),
            (Kind::RouteDown, Some(Recovery::Poll))
        );
        assert_eq!(
            kind(tunnel, "http://localhost:3000/", Some(true)).0,
            Kind::NotRunning
        );
        assert_eq!(kind(tunnel, public, Some(true)), (Kind::Other, None));
        assert_eq!(
            describe(refused, "http://localhost:3000/a", None)
                .host
                .as_deref(),
            Some("localhost:3000")
        );
        assert_eq!(describe(refused, "about:blank", None).host, None);
    }

    #[test]
    fn what_the_error_page_says_is_read() {
        let said = |code: &str| failure_of(&json!({ "code": code, "proceed": false }));
        assert_eq!(
            said("net::ERR_CERT_AUTHORITY_INVALID").map(|failure| failure.error),
            Some("ERR_CERT_AUTHORITY_INVALID".to_owned())
        );
        assert_eq!(
            said("DNS_PROBE_FINISHED_NXDOMAIN").map(|failure| failure.error),
            Some("ERR_NAME_NOT_RESOLVED".to_owned())
        );
        assert_eq!(said("HTTP ERROR 404"), None);
        assert_eq!(failure_of(&serde_json::Value::Null), None);
    }
}
