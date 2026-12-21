//! `WhisperConfig::remote_endpoint_url()` resolves the remote transcription
//! address from either spelling: a host (with an optional port) or a full
//! endpoint URL.
//!
//! This lives in `tests/` rather than a `#[cfg(test)]` module inside the
//! crate because the in-crate unit tests do not build on Windows.

use voxtype::config::WhisperConfig;

fn config(
    host: Option<&str>,
    port: Option<u16>,
    endpoint: Option<&str>,
) -> WhisperConfig {
    WhisperConfig {
        remote_host: host.map(str::to_string),
        remote_port: port,
        remote_endpoint: endpoint.map(str::to_string),
        ..WhisperConfig::default()
    }
}

fn resolve(host: Option<&str>, port: Option<u16>, endpoint: Option<&str>) -> Option<String> {
    config(host, port, endpoint).remote_endpoint_url()
}

#[test]
fn host_and_port_build_a_url() {
    assert_eq!(
        resolve(Some("192.168.1.100"), Some(8080), None),
        Some("http://192.168.1.100:8080".to_string())
    );
}

#[test]
fn host_without_port_keeps_the_default_scheme() {
    assert_eq!(
        resolve(Some("example.com"), None, None),
        Some("http://example.com".to_string())
    );
}

#[test]
fn port_in_the_host_wins_over_the_configured_port() {
    assert_eq!(
        resolve(Some("example.com:9000"), Some(8080), None),
        Some("http://example.com:9000".to_string())
    );
}

#[test]
fn scheme_in_the_host_is_kept() {
    assert_eq!(
        resolve(Some("https://secure.example.com"), Some(8443), None),
        Some("https://secure.example.com:8443".to_string())
    );
}

#[test]
fn bare_ipv6_host_is_bracketed() {
    assert_eq!(
        resolve(Some("::1"), Some(8080), None),
        Some("http://[::1]:8080".to_string())
    );
}

#[test]
fn bracketed_ipv6_host_keeps_its_brackets() {
    assert_eq!(
        resolve(Some("[::1]"), Some(8080), None),
        Some("http://[::1]:8080".to_string())
    );
}

#[test]
fn bracketed_ipv6_host_with_its_own_port_keeps_that_port() {
    assert_eq!(
        resolve(Some("[::1]:9000"), Some(8080), None),
        Some("http://[::1]:9000".to_string())
    );
}

#[test]
fn bare_ipv6_host_without_a_port_is_still_bracketed() {
    assert_eq!(
        resolve(Some("::1"), None, None),
        Some("http://[::1]".to_string())
    );
}

#[test]
fn trailing_slash_in_the_host_does_not_double_up() {
    assert_eq!(
        resolve(Some("example.com/"), None, None),
        Some("http://example.com".to_string())
    );
}

#[test]
fn endpoint_is_used_when_no_host_is_set() {
    assert_eq!(
        resolve(None, None, Some("http://box:8080")),
        Some("http://box:8080".to_string())
    );
}

#[test]
fn endpoint_is_used_when_the_host_is_empty() {
    assert_eq!(
        resolve(Some(""), None, Some("http://box:8080")),
        Some("http://box:8080".to_string())
    );
}

#[test]
fn endpoint_is_used_when_the_host_is_only_whitespace() {
    assert_eq!(
        resolve(Some("   "), None, Some("http://box:8080")),
        Some("http://box:8080".to_string())
    );
}

#[test]
fn host_and_port_win_over_the_endpoint() {
    assert_eq!(
        resolve(Some("192.168.1.100"), Some(8080), Some("http://other:9000")),
        Some("http://192.168.1.100:8080".to_string())
    );
}

#[test]
fn nothing_configured_resolves_to_nothing() {
    assert_eq!(resolve(None, None, None), None);
}

#[test]
fn an_empty_endpoint_resolves_to_nothing() {
    assert_eq!(resolve(None, None, Some("")), None);
    assert_eq!(resolve(None, None, Some("   ")), None);
}

#[test]
fn endpoint_without_a_scheme_gets_http() {
    assert_eq!(
        resolve(None, None, Some("box:8080")),
        Some("http://box:8080".to_string())
    );
}

#[test]
fn endpoint_with_a_scheme_is_kept() {
    assert_eq!(
        resolve(None, None, Some("https://api.openai.com")),
        Some("https://api.openai.com".to_string())
    );
}

#[test]
fn endpoint_keeps_its_path() {
    assert_eq!(
        resolve(None, None, Some("https://api.openai.com/v1")),
        Some("https://api.openai.com/v1".to_string())
    );
}

#[test]
fn endpoint_trailing_slash_is_dropped() {
    assert_eq!(
        resolve(None, None, Some("http://box:8080/")),
        Some("http://box:8080".to_string())
    );
}

#[test]
fn a_port_without_a_host_is_ignored() {
    assert_eq!(
        resolve(None, Some(8080), Some("http://box:8080")),
        Some("http://box:8080".to_string())
    );
}

#[test]
fn a_host_may_carry_a_path() {
    assert_eq!(
        resolve(Some("example.com/v1"), Some(8080), None),
        Some("http://example.com:8080/v1".to_string())
    );
}
