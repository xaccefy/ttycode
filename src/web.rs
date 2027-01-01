//! Fetching things from the web: the gallery of extensions, and images in pages.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        // Deprecated for having no defense against the computers of a far future. What is fetched is
        // public anyway, and the library that has one is five times as large.
        #[allow(deprecated)]
        let crypto = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = ureq::Agent::config_builder()
            .tls_config(ureq::tls::TlsConfig::builder().unversioned_rustls_crypto_provider(crypto).build())
            .user_agent(concat!("ttycode/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(Duration::from_secs(10)))
            .max_redirects(8)
            .build();
        config.into()
    })
}

fn describe(error: &ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(404) => "not found".into(),
        ureq::Error::StatusCode(code) => format!("the server answered with status {code}"),
        ureq::Error::HostNotFound => "the server could not be found; is there a connection?".into(),
        other => other.to_string(),
    }
}

/// Fetches up to `most` bytes.
pub fn get(url: &str, timeout: Duration, most: u64) -> Result<Vec<u8>, String> {
    let mut response = agent().get(url).config().timeout_global(Some(timeout)).build().call().map_err(|e| describe(&e))?;
    response.body_mut().with_config().limit(most).read_to_vec().map_err(|e| describe(&e))
}

pub fn get_json(url: &str) -> Result<serde_json::Value, String> {
    let bytes = get(url, Duration::from_secs(30), 32 << 20)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("the server sent something unreadable: {e}"))
}

pub fn post_json(url: &str, body: &serde_json::Value, accept: &str) -> Result<serde_json::Value, String> {
    let request = agent().post(url).header("content-type", "application/json").header("accept", accept);
    let mut response = request.config().timeout_global(Some(Duration::from_secs(30))).build().send(body.to_string().as_bytes()).map_err(|e| describe(&e))?;
    let bytes = response.body_mut().with_config().limit(32 << 20).read_to_vec().map_err(|e| describe(&e))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("the server sent something unreadable: {e}"))
}

/// Fetches into a file, telling now and then how much is there of how much.
pub fn download(url: &str, to: &Path, progress: &dyn Fn(u64, Option<u64>)) -> Result<(), String> {
    let mut response = agent().get(url).config().timeout_global(Some(Duration::from_secs(1800))).build().call().map_err(|e| describe(&e))?;
    let whole = response.headers().get("content-length").and_then(|l| l.to_str().ok()?.parse().ok());
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let part = to.with_extension("part");
    let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut from = response.body_mut().with_config().limit(u64::MAX).reader();
    let mut buf = vec![0u8; 128 << 10];
    let (mut done, mut told) = (0u64, 0u64);
    loop {
        let count = from.read(&mut buf).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        file.write_all(&buf[..count]).map_err(|e| e.to_string())?;
        done += count as u64;
        if done - told > 512 << 10 {
            told = done;
            progress(done, whole);
        }
    }
    drop(file);
    std::fs::rename(&part, to).map_err(|e| e.to_string())
}

/// Writes text so that it can stand in an address.
pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The opposite of `escape`.
pub fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |i: usize| bytes.get(i).and_then(|b| (*b as char).to_digit(16));
        match (bytes[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(a), Some(b)) => {
                out.push((a * 16 + b) as u8);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_escaped_and_read_back() {
        assert_eq!(escape("a b/ö?"), "a%20b%2F%C3%B6%3F");
        assert_eq!(unescape("a%20b%2F%C3%B6%3F"), "a b/ö?");
        assert_eq!(unescape("100%"), "100%");
    }
}
