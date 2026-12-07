//! Several keys for one provider: when an account's credit, quota or spending
//! cap is used up, the next key is tried. Nothing else switches keys: not a
//! rate limit (wait instead), not a refused key, not a network error. And a
//! reply that has already started is never retried with another key.

use crate::{Endpoint, Error, Message};
use std::sync::atomic::AtomicBool;

/// The most keys kept for one provider.
pub const MAX_KEYS: usize = 5;

/// Sends one chat with the endpoint's key, calling back with each piece of the reply.
pub type SendFn<'a> = dyn Fn(&Endpoint, &AtomicBool, &mut dyn FnMut(&str)) -> Result<String, Error> + 'a;

/// Whether a failed request may be retried with the next key.
pub fn should_switch(error: &Error, reply_started: bool) -> bool {
    matches!(error, Error::QuotaExhausted(_)) && !reply_started
}

/// Sends one chat with `keys[start]`, moving on to the next key each time an
/// account turns out to be out of credit before the reply starts.
/// `on_switch(to, error)` is called before each switch. Returns the reply and
/// the index of the key that answered.
#[allow(clippy::too_many_arguments)]
pub fn chat_with_keys(
    send: &SendFn<'_>,
    endpoint: &Endpoint,
    keys: &[String],
    start: usize,
    cancel: &AtomicBool,
    on_text: &mut dyn FnMut(&str),
    on_switch: &mut dyn FnMut(usize, &Error),
) -> Result<(String, usize), Error> {
    let mut endpoint = endpoint.clone();
    let mut i = start;
    loop {
        endpoint.api_key = keys.get(i).cloned().or_else(|| endpoint.api_key.take());
        let mut started = false;
        let result = send(&endpoint, cancel, &mut |t| {
            started = true;
            on_text(t)
        });
        match result {
            Ok(text) => return Ok((text, i)),
            Err(e) if should_switch(&e, started) && i + 1 < keys.len() => {
                on_switch(i + 1, &e);
                i += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Sends a chat through the real client with the keys in turn.
#[allow(clippy::too_many_arguments)]
pub fn chat_failover(
    client: &crate::Client,
    endpoint: &Endpoint,
    keys: &[String],
    start: usize,
    system: Option<&str>,
    messages: &[Message],
    cancel: &AtomicBool,
    on_text: &mut dyn FnMut(&str),
    on_switch: &mut dyn FnMut(usize, &Error),
) -> Result<(String, usize), Error> {
    let send = |e: &Endpoint, cancel: &AtomicBool, on_text: &mut dyn FnMut(&str)| {
        client.chat(e, system, messages, cancel, on_text).map(|r| r.text)
    };
    chat_with_keys(&send, endpoint, keys, start, cancel, on_text, on_switch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Provider;
    use std::cell::RefCell;

    fn quota() -> Error {
        Error::QuotaExhausted("credit balance too low".into())
    }

    /// The result, the keys tried, and the keys switched to.
    type Outcome = (Result<(String, usize), Error>, Vec<String>, Vec<usize>);

    /// A provider whose answer depends on the key used.
    fn run(
        keys: &[&str],
        start: usize,
        answer: impl Fn(&str, &mut dyn FnMut(&str)) -> Result<String, Error>,
    ) -> Outcome {
        let tried = RefCell::new(Vec::new());
        let send = |e: &Endpoint, _: &AtomicBool, on_text: &mut dyn FnMut(&str)| {
            let key = e.api_key.clone().unwrap();
            tried.borrow_mut().push(key.clone());
            answer(&key, on_text)
        };
        let keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
        let mut switches = Vec::new();
        let endpoint = Endpoint::new(Provider::Anthropic, None);
        let result =
            chat_with_keys(&send, &endpoint, &keys, start, &AtomicBool::new(false), &mut |_| {}, &mut |to, _| {
                switches.push(to)
            });
        (result, tried.into_inner(), switches)
    }

    #[test]
    fn a_used_up_account_moves_on_to_the_next_key() {
        let (result, tried, switches) = run(&["a", "b", "c"], 0, |key, on_text| match key {
            "a" | "b" => Err(quota()),
            _ => {
                on_text("hi");
                Ok("hi".into())
            }
        });
        assert_eq!(result, Ok(("hi".into(), 2)));
        assert_eq!(tried, ["a", "b", "c"]);
        assert_eq!(switches, [1, 2]);
    }

    #[test]
    fn rate_limits_and_other_errors_never_switch() {
        for error in [
            Error::RateLimited { message: "slow down".into(), retry_after_secs: Some(5) },
            Error::BadKey("revoked".into()),
            Error::Unavailable("overloaded".into()),
            Error::Network("offline".into()),
        ] {
            let e = error.clone();
            let (result, tried, switches) = run(&["a", "b"], 0, move |_, _| Err(e.clone()));
            assert_eq!(result, Err(error));
            assert_eq!(tried, ["a"], "only the first key is tried");
            assert!(switches.is_empty());
        }
    }

    #[test]
    fn a_reply_that_started_is_not_resent_with_another_key() {
        let (result, tried, _) = run(&["a", "b"], 0, |_, on_text| {
            on_text("partial");
            Err(quota())
        });
        assert_eq!(result, Err(quota()));
        assert_eq!(tried, ["a"]);
    }

    #[test]
    fn the_last_key_reports_the_error_and_earlier_used_up_keys_are_skipped() {
        let (result, tried, switches) = run(&["a", "b"], 1, |_, _| Err(quota()));
        assert_eq!(result, Err(quota()));
        assert_eq!(tried, ["b"], "starts at the key in use");
        assert!(switches.is_empty());
    }
}
