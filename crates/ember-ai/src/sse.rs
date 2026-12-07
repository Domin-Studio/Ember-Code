//! Server-sent events (the `text/event-stream` format streamed replies use),
//! read line by line as they arrive.

/// One event: its `event:` name, if any, and its `data:` lines joined by `\n`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Collects lines into events; an empty line ends an event.
#[derive(Default)]
pub struct SseParser {
    event: Option<String>,
    data: Vec<String>,
}

impl SseParser {
    /// Takes one line (with or without its line ending) and returns the
    /// event it completes, if any.
    pub fn line(&mut self, line: &str) -> Option<SseEvent> {
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            return self.finish();
        }
        if line.starts_with(':') {
            return None; // a comment, e.g. OpenRouter's ": OPENROUTER PROCESSING"
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => self.data.push(value.to_string()),
            _ => {} // id, retry: not needed
        }
        None
    }

    /// Ends the stream: an event still being collected is returned.
    pub fn finish(&mut self) -> Option<SseEvent> {
        let event = self.event.take();
        if self.data.is_empty() {
            return None;
        }
        Some(SseEvent { event, data: std::mem::take(&mut self.data).join("\n") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_split_on_blank_lines() {
        let text =
            "event: message_start\r\ndata: {\"a\":1}\r\n\r\n: comment\n\ndata: one\ndata:two\nid: 7\n\ndata: [DONE]";
        let mut p = SseParser::default();
        let mut got: Vec<SseEvent> = text.split_inclusive('\n').filter_map(|l| p.line(l)).collect();
        got.extend(p.finish());
        assert_eq!(
            got,
            [
                SseEvent { event: Some("message_start".into()), data: "{\"a\":1}".into() },
                SseEvent { event: None, data: "one\ntwo".into() },
                SseEvent { event: None, data: "[DONE]".into() },
            ]
        );
    }
}
