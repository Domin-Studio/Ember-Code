//! Discord Rich Presence over Discord's local IPC socket (a named pipe on
//! Windows, a Unix socket elsewhere). Nothing goes over the network from
//! Ember Code itself: the running Discord app does that, and only while the
//! user has turned the feature on.
//!
//! Protocol: frames of `[opcode: u32 LE][length: u32 LE][JSON]`. A handshake
//! (`op 0`, `{v: 1, client_id}`) is answered with a `READY` dispatch; then
//! `SET_ACTIVITY` commands (`op 1`) set or clear the presence.

use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;

/// Discord accepts about five activity updates per 20 seconds.
const MIN_INTERVAL: Duration = Duration::from_secs(4);
/// How often to look for Discord again when it isn't running.
const RETRY: Duration = Duration::from_secs(30);

/// What the presence shows. Only these fields are ever sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    /// First line, e.g. "Editing main.rs" (or just "Editing").
    pub details: String,
    /// Second line, e.g. "in Ember-Code"; empty to leave it out.
    pub state: String,
    /// Unix time the session started (shown as "elapsed").
    pub start: u64,
    /// Key of an image uploaded to the Discord application (may be missing).
    pub large_image: String,
    pub large_text: String,
}

pub fn encode(op: u32, payload: &Value) -> Vec<u8> {
    let body = payload.to_string().into_bytes();
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&op.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    frame
}

/// Reads one frame (opcode and JSON). Frames over 1 MB are refused.
pub fn read_frame(r: &mut impl Read) -> io::Result<(u32, Value)> {
    let mut header = [0u8; 8];
    r.read_exact(&mut header)?;
    let op = u32::from_le_bytes(header[..4].try_into().expect("4 bytes"));
    let len = u32::from_le_bytes(header[4..].try_into().expect("4 bytes")) as usize;
    if len > 1 << 20 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    let value = serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((op, value))
}

/// The `SET_ACTIVITY` command; `None` clears the presence.
pub fn set_activity_command(pid: u32, activity: Option<&Activity>, nonce: u64) -> Value {
    let activity = activity.map(|a| {
        let mut v = json!({
            "details": a.details,
            "timestamps": { "start": a.start },
            "assets": { "large_image": a.large_image, "large_text": a.large_text },
        });
        if !a.state.is_empty() {
            v["state"] = json!(a.state);
        }
        v
    });
    json!({ "cmd": "SET_ACTIVITY", "args": { "pid": pid, "activity": activity }, "nonce": nonce.to_string() })
}

/// An open, handshaken connection to Discord.
pub struct Connection<S: Read + Write> {
    stream: S,
    nonce: u64,
}

impl<S: Read + Write> Connection<S> {
    /// Says hello and waits for Discord's READY.
    pub fn handshake(mut stream: S, client_id: &str) -> io::Result<Self> {
        stream.write_all(&encode(OP_HANDSHAKE, &json!({ "v": 1, "client_id": client_id })))?;
        let (op, reply) = read_frame(&mut stream)?;
        if op == OP_CLOSE || reply.get("evt").and_then(Value::as_str) != Some("READY") {
            let why = reply.get("message").and_then(Value::as_str).unwrap_or("handshake refused").to_string();
            return Err(io::Error::new(io::ErrorKind::ConnectionRefused, why));
        }
        Ok(Self { stream, nonce: 0 })
    }

    /// Sets (or with `None` clears) the activity and reads Discord's answer.
    pub fn set_activity(&mut self, activity: Option<&Activity>) -> io::Result<()> {
        self.nonce += 1;
        let cmd = set_activity_command(std::process::id(), activity, self.nonce);
        self.stream.write_all(&encode(OP_FRAME, &cmd))?;
        let (op, reply) = read_frame(&mut self.stream)?;
        if op == OP_CLOSE || reply.get("evt").and_then(Value::as_str) == Some("ERROR") {
            let why = reply.pointer("/data/message").and_then(Value::as_str).unwrap_or("rejected").to_string();
            return Err(io::Error::other(why));
        }
        Ok(())
    }
}

/// Connects to the local Discord app (tries the ten IPC slots Discord uses).
pub fn connect(client_id: &str) -> io::Result<Connection<Box<dyn Stream>>> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "Discord isn't running");
    for slot in 0..10 {
        match open_slot(slot) {
            Ok(stream) => match Connection::handshake(stream, client_id) {
                Ok(c) => return Ok(c),
                Err(e) => last = e,
            },
            Err(e) => last = e,
        }
    }
    Err(last)
}

pub trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

#[cfg(windows)]
fn open_slot(slot: u32) -> io::Result<Box<dyn Stream>> {
    let f = std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{slot}"))?;
    Ok(Box::new(f))
}

#[cfg(unix)]
fn open_slot(slot: u32) -> io::Result<Box<dyn Stream>> {
    let dirs = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"].iter().filter_map(|v| std::env::var(v).ok());
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no Discord socket");
    for dir in dirs.chain(std::iter::once("/tmp".to_string())) {
        match std::os::unix::net::UnixStream::connect(format!("{dir}/discord-ipc-{slot}")) {
            Ok(s) => return Ok(Box::new(s)),
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(not(any(windows, unix)))]
fn open_slot(_: u32) -> io::Result<Box<dyn Stream>> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "no Discord IPC on this platform"))
}

/// Keeps the presence up to date from a background thread: connects when
/// Discord is running, coalesces bursts of updates, and clears the presence
/// when dropped.
pub struct Presence {
    tx: Sender<Option<Activity>>,
}

impl Presence {
    pub fn start(client_id: String) -> Self {
        let (tx, rx) = channel::<Option<Activity>>();
        std::thread::Builder::new()
            .name("discord-presence".into())
            .spawn(move || run(client_id, rx, connect))
            .expect("spawn discord thread");
        Self { tx }
    }

    /// A presence that never connects (updates are dropped). For tests.
    pub fn detached() -> Self {
        let (tx, rx) = channel();
        drop(rx);
        Self { tx }
    }

    /// Shows `activity` (or nothing).
    pub fn update(&self, activity: Option<Activity>) {
        let _ = self.tx.send(activity);
    }
}

/// The worker loop, with the connector injectable for tests.
fn run<S: Read + Write>(
    client_id: String,
    rx: Receiver<Option<Activity>>,
    open: impl Fn(&str) -> io::Result<Connection<S>>,
) {
    let mut conn: Option<Connection<S>> = None;
    let mut wanted: Option<Activity> = None;
    let mut sent: Option<Option<Activity>> = None; // what Discord shows, if known
    let mut last_send = Instant::now().checked_sub(MIN_INTERVAL).unwrap_or_else(Instant::now);
    let mut next_try = Instant::now();
    loop {
        // Take the newest request, waiting at most until the next retry/send slot.
        let wait = if sent.as_ref() == Some(&wanted) { RETRY } else { MIN_INTERVAL.min(RETRY) };
        match rx.recv_timeout(wait) {
            Ok(a) => {
                wanted = a;
                while let Ok(newer) = rx.try_recv() {
                    wanted = newer;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(c) = conn.as_mut() {
                    let _ = c.set_activity(None);
                }
                return;
            }
        }
        if sent.as_ref() == Some(&wanted) {
            continue;
        }
        if conn.is_none() && Instant::now() >= next_try {
            match open(&client_id) {
                Ok(c) => conn = Some(c),
                Err(_) => next_try = Instant::now() + RETRY,
            }
        }
        let Some(c) = conn.as_mut() else { continue };
        let since = last_send.elapsed();
        if since < MIN_INTERVAL {
            std::thread::sleep(MIN_INTERVAL - since);
            while let Ok(newer) = rx.try_recv() {
                wanted = newer;
            }
        }
        last_send = Instant::now();
        match c.set_activity(wanted.as_ref()) {
            Ok(()) => sent = Some(wanted.clone()),
            Err(_) => {
                // Discord closed or refused: reconnect later and resend.
                conn = None;
                sent = None;
                next_try = Instant::now() + RETRY;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{PipeReader, PipeWriter};

    /// One end of an in-memory bidirectional pipe.
    struct Duplex(PipeReader, PipeWriter);
    impl Read for Duplex {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }
    impl Write for Duplex {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.1.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.1.flush()
        }
    }

    /// A fake Discord: answers the handshake, records every command.
    fn fake_discord() -> (Duplex, std::thread::JoinHandle<Vec<Value>>) {
        let (client_r, server_w) = std::io::pipe().unwrap();
        let (server_r, client_w) = std::io::pipe().unwrap();
        let server = std::thread::spawn(move || {
            let mut s = Duplex(server_r, server_w);
            let mut seen = Vec::new();
            while let Ok((op, msg)) = read_frame(&mut s) {
                let reply = if op == OP_HANDSHAKE {
                    json!({"cmd": "DISPATCH", "evt": "READY", "data": {"v": 1}})
                } else {
                    json!({"cmd": msg["cmd"], "nonce": msg["nonce"], "data": {}})
                };
                seen.push(msg);
                if s.write_all(&encode(OP_FRAME, &reply)).is_err() {
                    break;
                }
            }
            seen
        });
        (Duplex(client_r, client_w), server)
    }

    #[test]
    fn frames_round_trip() {
        let v = json!({"a": [1, 2], "b": "é"});
        let bytes = encode(OP_FRAME, &v);
        assert_eq!(&bytes[..4], &1u32.to_le_bytes());
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize, bytes.len() - 8);
        assert_eq!(read_frame(&mut &bytes[..]).unwrap(), (OP_FRAME, v));
        let mut huge = encode(OP_FRAME, &json!(1));
        huge[4..8].copy_from_slice(&(2u32 << 20).to_le_bytes());
        assert!(read_frame(&mut &huge[..]).is_err(), "oversized frames are refused");
    }

    #[test]
    fn activity_payload_only_has_what_is_shown() {
        let a = Activity {
            details: "Editing".into(),
            state: String::new(),
            start: 1700,
            large_image: "ember-code".into(),
            large_text: "Ember Code".into(),
        };
        let cmd = set_activity_command(42, Some(&a), 7);
        assert_eq!(cmd["cmd"], "SET_ACTIVITY");
        assert_eq!(cmd["args"]["pid"], 42);
        assert_eq!(cmd["args"]["activity"]["details"], "Editing");
        assert!(cmd["args"]["activity"].get("state").is_none(), "an empty second line is left out");
        assert_eq!(cmd["args"]["activity"]["timestamps"]["start"], 1700);
        assert!(set_activity_command(42, None, 8)["args"]["activity"].is_null(), "clearing sends null");
    }

    #[test]
    fn handshake_then_set_and_clear() {
        let (stream, server) = fake_discord();
        let mut conn = Connection::handshake(stream, "1234").unwrap();
        let a = Activity { details: "Editing main.rs".into(), state: "in Ember-Code".into(), ..Default::default() };
        conn.set_activity(Some(&a)).unwrap();
        conn.set_activity(None).unwrap();
        drop(conn);
        let seen = server.join().unwrap();
        assert_eq!(seen[0], json!({"v": 1, "client_id": "1234"}));
        assert_eq!(seen[1]["args"]["activity"]["state"], "in Ember-Code");
        assert!(seen[2]["args"]["activity"].is_null());
    }

    #[test]
    fn worker_coalesces_updates_and_clears_on_exit() {
        let (stream, server) = fake_discord();
        let stream = std::sync::Mutex::new(Some(stream));
        let (tx, rx) = channel();
        let a = |d: &str| Some(Activity { details: d.into(), ..Default::default() });
        tx.send(a("one")).unwrap();
        tx.send(a("two")).unwrap();
        tx.send(a("three")).unwrap();
        drop(tx); // the worker sends the newest, then clears and stops
        run("1".into(), rx, |id| {
            let s = stream.lock().unwrap().take().ok_or_else(|| io::Error::other("only one connection"))?;
            Connection::handshake(s, id)
        });
        let seen = server.join().unwrap();
        let details: Vec<Value> = seen[1..].iter().map(|m| m["args"]["activity"]["details"].clone()).collect();
        assert_eq!(details, vec![json!("three"), Value::Null], "only the newest, then cleared: {seen:?}");
    }
}
