//! Test fixture: `fetch` and secrets. The URL to fetch comes from the
//! plugin's `url` setting; results are written to the log.

wit_bindgen::generate!({
    world: "extension",
    path: "../../../../../sdk/wit",
});

use ember::plugin::{host, integrations};
use exports::ember::plugin::plugin::{Command, Guest};

struct Fixture;

impl Guest for Fixture {
    fn activate() -> Vec<Command> {
        ["fetch", "post", "many", "secrets", "read-secret"]
            .iter()
            .map(|id| Command { id: id.to_string(), title: id.to_string() })
            .collect()
    }

    fn run_command(id: String) -> Result<(), String> {
        let url = integrations::get_config("url").unwrap_or_default();
        match id.as_str() {
            "fetch" => {
                let r = integrations::fetch(&integrations::HttpRequest {
                    method: "GET".into(),
                    url,
                    headers: vec![("X-Test".into(), "yes".into())],
                    body: None,
                })?;
                let kind = r.headers.iter().find(|(k, _)| k == "content-type").map(|(_, v)| v.clone());
                host::log(&format!(
                    "status={} type={} body={}",
                    r.status,
                    kind.unwrap_or_default(),
                    String::from_utf8_lossy(&r.body)
                ));
            }
            "post" => {
                let r = integrations::fetch(&integrations::HttpRequest {
                    method: "post".into(),
                    url,
                    headers: vec![("Content-Type".into(), "application/json".into())],
                    body: Some(b"{\"a\":1}".to_vec()),
                })?;
                host::log(&format!("status={} body={}", r.status, String::from_utf8_lossy(&r.body)));
            }
            "many" => {
                let mut n = 0;
                let error = loop {
                    let req = integrations::HttpRequest {
                        method: "GET".into(),
                        url: url.clone(),
                        headers: Vec::new(),
                        body: None,
                    };
                    match integrations::fetch(&req) {
                        Ok(_) => n += 1,
                        Err(e) => break e,
                    }
                };
                host::log(&format!("fetched {n}, then: {error}"));
            }
            "secrets" => {
                host::log(&format!("before={:?}", integrations::secret_get("token")?));
                integrations::secret_set("token", "abc123")?;
                host::log(&format!("after={:?}", integrations::secret_get("token")?));
                integrations::secret_delete("token")?;
                host::log(&format!("deleted={:?}", integrations::secret_get("token")?));
                integrations::secret_set("kept", "still here")?;
                if let Err(e) = integrations::secret_set("bad/key", "x") {
                    host::log(&format!("bad key: {e}"));
                }
            }
            "read-secret" => host::log(&format!("kept={:?}", integrations::secret_get("kept")?)),
            _ => {}
        }
        Ok(())
    }

    fn active_file_changed(_path: Option<String>) {}
}

export!(Fixture);
