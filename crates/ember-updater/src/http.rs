//! Minimal HTTP abstraction so the update logic is testable without a network.

use crate::{Result, UpdateError};
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

pub struct Response {
    pub status: u16,
    pub etag: Option<String>,
    pub body: Box<dyn Read + Send>,
}

pub trait Http: Send + Sync {
    /// GET `url` with extra `headers`. Non-2xx statuses are returned, not errors.
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response>;
}

/// Reads at most `limit` bytes; more than that is an error (protects against
/// unexpectedly huge responses).
pub fn read_limited(mut body: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    (&mut body).take(limit + 1).read_to_end(&mut out).map_err(|e| UpdateError::Network(e.to_string()))?;
    if out.len() as u64 > limit {
        return Err(UpdateError::Invalid(format!("response larger than {limit} bytes")));
    }
    Ok(out)
}

/// The real client: HTTPS only, rustls with the `ring` provider, certificates
/// checked by the operating system's verifier (respects enterprise roots).
pub struct UreqHttp {
    agent: ureq::Agent,
}

impl UreqHttp {
    pub fn new(user_agent: &str) -> Self {
        Self::build(user_agent, true)
    }

    /// Allows plain `http://` — only for tests against a local server.
    #[cfg(test)]
    pub(crate) fn insecure_for_tests() -> Self {
        Self::build("ember-updater-test", false)
    }

    fn build(user_agent: &str, https_only: bool) -> Self {
        // `ring` is deprecated in rustls 0.23.48 only for lacking post-quantum key
        // exchange; classic TLS 1.2/1.3 is fully supported. The alternative
        // (aws-lc-rs) needs CMake + NASM to build on Windows. Revisit with rustls 0.24.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(provider))
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(https_only)
            .http_status_as_error(false)
            .user_agent(user_agent)
            .max_redirects(5)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(30 * 60)))
            .build()
            .into();
        Self { agent }
    }
}

impl Http for UreqHttp {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response> {
        let mut req = self.agent.get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let resp = req.call().map_err(|e| UpdateError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_owned);
        Ok(Response { status, etag, body: Box::new(resp.into_body().into_reader()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// One-shot HTTP/1.1 server on localhost; returns the request head it saw.
    fn serve_once(response: &'static [u8]) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                head.push_str(&line);
            }
            stream.write_all(response).unwrap();
            head
        });
        (url, handle)
    }

    #[test]
    fn real_client_sends_headers_and_reads_partial_content() {
        let (url, server) = serve_once(
            b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nETag: \"v1\"\r\nConnection: close\r\n\r\nhello",
        );
        let resp = UreqHttp::insecure_for_tests().get(&url, &[("Range", "bytes=10-")]).unwrap();
        assert_eq!(resp.status, 206);
        assert_eq!(resp.etag.as_deref(), Some("\"v1\""));
        assert_eq!(read_limited(resp.body, 100).unwrap(), b"hello");
        let head = server.join().unwrap().to_ascii_lowercase();
        assert!(head.contains("range: bytes=10-"), "{head}");
        assert!(head.contains("user-agent: ember-updater-test"), "{head}");
    }

    #[test]
    fn real_client_refuses_plain_http() {
        let err = UreqHttp::new("t").get("http://127.0.0.1:9/x", &[]).err().unwrap();
        assert!(matches!(err, UpdateError::Network(_)));
    }

    #[test]
    fn read_limited_rejects_oversized_bodies() {
        assert!(read_limited(&b"12345"[..], 4).is_err());
        assert_eq!(read_limited(&b"1234"[..], 4).unwrap(), b"1234");
    }
}
