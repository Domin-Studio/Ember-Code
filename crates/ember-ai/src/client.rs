//! Sending requests: blocking, meant for a background thread.

use crate::{Delta, Endpoint, Error, Message, SseParser, chat_request, classify, models_request, parse_event};
use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The most of an error response or model list that is read.
const MAX_BODY: u64 = 4 << 20;

/// A finished reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
}

/// An HTTP client for chats: HTTPS (plain HTTP only to this computer, see
/// [`crate::check_base_url`]), certificates checked by the operating system,
/// and no redirects, so a key is only ever sent to the address it was set for.
pub struct Client {
    agent: ureq::Agent,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    pub fn new() -> Self {
        // `ring` as in ember-updater: aws-lc-rs needs CMake + NASM on Windows.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(provider))
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            // Addresses are checked before every request instead: Ollama is plain HTTP on localhost.
            .https_only(false)
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent(concat!("ember-code/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(Duration::from_secs(15)))
            // A local model may take minutes to load before it answers.
            .timeout_recv_response(Some(Duration::from_secs(300)))
            .timeout_recv_body(Some(Duration::from_secs(30 * 60)))
            .build()
            .into();
        Client { agent }
    }

    /// Sends a chat and calls `on_text` with each piece of the reply as it
    /// arrives. Setting `cancel` stops at the next piece.
    pub fn chat(
        &self,
        endpoint: &Endpoint,
        system: Option<&str>,
        messages: &[Message],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Reply, Error> {
        let req = chat_request(endpoint, system, messages)?;
        let mut call = self.agent.post(&req.url);
        for (k, v) in &req.headers {
            call = call.header(*k, v);
        }
        let resp = call.send(req.body.to_string()).map_err(|e| Error::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
        let body = resp.into_body().into_reader();
        if !(200..300).contains(&status) {
            return Err(classify(status, &read_limited(body)?, retry_after.as_deref()));
        }
        let api = endpoint.provider.api();
        let mut reader = BufReader::new(body);
        let mut parser = SseParser::default();
        let mut text = String::new();
        let mut line = String::new();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            line.clear();
            let n = reader.read_line(&mut line).map_err(|e| Error::Network(e.to_string()))?;
            let event = if n == 0 { parser.finish() } else { parser.line(&line) };
            if let Some(event) = event {
                match parse_event(api, &event) {
                    Delta::Text(t) => {
                        text.push_str(&t);
                        on_text(&t);
                    }
                    Delta::Done => return Ok(Reply { text }),
                    Delta::Error(e) => return Err(e),
                    Delta::Other => {}
                }
            }
            if n == 0 {
                return Err(Error::Network("the reply was cut off before it finished".into()));
            }
        }
    }

    /// The models the account can use, sorted.
    pub fn models(&self, endpoint: &Endpoint) -> Result<Vec<String>, Error> {
        let req = models_request(endpoint)?;
        let mut call = self.agent.get(&req.url);
        for (k, v) in &req.headers {
            call = call.header(*k, v);
        }
        let resp = call.call().map_err(|e| Error::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = read_limited(resp.into_body().into_reader())?;
        if !(200..300).contains(&status) {
            return Err(classify(status, &body, None));
        }
        crate::parse_models(&body)
    }
}

fn read_limited(body: impl Read) -> Result<String, Error> {
    let mut out = Vec::new();
    body.take(MAX_BODY).read_to_end(&mut out).map_err(|e| Error::Network(e.to_string()))?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Provider;
    use std::io::Write;
    use std::net::TcpListener;

    /// A one-shot HTTP/1.1 server on localhost. Returns its address and the
    /// request it received (head and body).
    fn serve_once(response: String) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
            head + "\r\n" + &String::from_utf8(body).unwrap()
        });
        (url, handle)
    }

    fn sse(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}")
    }

    fn local(provider: Provider, url: &str) -> Endpoint {
        Endpoint { provider, base_url: url.into(), api_key: Some("test-key".into()), model: "m".into() }
    }

    #[test]
    fn streams_an_openai_compatible_reply() {
        let (url, server) = serve_once(sse(concat!(
            ": OPENROUTER PROCESSING\n\n",
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: [DONE]\n\n",
        )));
        let mut pieces = Vec::new();
        let reply = Client::new()
            .chat(&local(Provider::OpenRouter, &url), None, &[Message::user("Hi")], &AtomicBool::new(false), &mut |t| {
                pieces.push(t.to_string())
            })
            .unwrap();
        assert_eq!(reply.text, "Hello");
        assert_eq!(pieces, ["Hel", "lo"]);
        let request = server.join().unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.starts_with("post /chat/completions "), "{request}");
        assert!(lower.contains("authorization: bearer test-key"), "{request}");
        assert!(request.contains("\"stream\":true"), "{request}");
    }

    #[test]
    fn streams_an_anthropic_reply() {
        let (url, server) = serve_once(sse(concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi \"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"there\"}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        )));
        let reply = Client::new()
            .chat(
                &local(Provider::Anthropic, &url),
                Some("sys"),
                &[Message::user("Hi")],
                &AtomicBool::new(false),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(reply.text, "Hi there");
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("post /v1/messages "), "{request}");
        assert!(request.contains("x-api-key: test-key"), "{request}");
        assert!(request.contains("anthropic-version: 2026-10-21"), "{request}");
    }

    #[test]
    fn errors_are_sorted_from_the_response() {
        let body = r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#;
        let (url, _server) = serve_once(format!(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ));
        let err = Client::new()
            .chat(&local(Provider::Anthropic, &url), None, &[Message::user("Hi")], &AtomicBool::new(false), &mut |_| {})
            .unwrap_err();
        assert_eq!(err, Error::RateLimited { message: "slow down".into(), retry_after_secs: Some(30) });
    }

    #[test]
    fn a_stream_that_stops_early_is_an_error_and_cancel_stops_it() {
        let (url, _server) = serve_once(sse("data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n"));
        let err = Client::new()
            .chat(&local(Provider::OpenAi, &url), None, &[Message::user("Hi")], &AtomicBool::new(false), &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, Error::Network(m) if m.contains("cut off")));

        let (url, _server) =
            serve_once(sse("data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\ndata: [DONE]\n\n"));
        let cancel = AtomicBool::new(false);
        let err = Client::new()
            .chat(&local(Provider::OpenAi, &url), None, &[Message::user("Hi")], &cancel, &mut |_| {
                cancel.store(true, Ordering::Relaxed)
            })
            .unwrap_err();
        assert_eq!(err, Error::Cancelled);
    }

    #[test]
    fn lists_models_and_refuses_redirects() {
        let body = r#"{"data":[{"id":"b"},{"id":"a"}]}"#;
        let (url, server) =
            serve_once(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()));
        assert_eq!(Client::new().models(&local(Provider::Ollama, &url)).unwrap(), ["a", "b"]);
        assert!(server.join().unwrap().to_ascii_lowercase().starts_with("get /models "));

        // A redirect is not followed (the key would go to the new address).
        let (url, _server) = serve_once(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        );
        let err = Client::new().models(&local(Provider::OpenAi, &url)).unwrap_err();
        assert!(matches!(err, Error::Rejected(_)), "{err:?}");
    }
}
