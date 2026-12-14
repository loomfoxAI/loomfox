//! The Loomfox browser's socket: the app listens on `browser.sock` in [`crate::dir`] (0600, in
//! the host's 0700 folder, peers of another user dropped), and `loomfox browser …` connects to
//! ask it for a step. One JSON line goes in and one JSON line comes back per connection.
//!
//! Request: `{"company": path, "worker": id, "task", "project", "step", "url", "target", "text"}`.
//! Reply: `{"status": "done" | "waiting" | "refused" | "failed", "message", "approval", "page"}`.
//! The app applies the worker's browser rules to every step (`loomfox_core::browser::gate`):
//! the command only carries it.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::transport::{self, Listener};

/// The longest request or reply line read.
const MAX_LINE: u64 = 4 << 20;

/// How long `loomfox browser` waits for the app (a page may take a while to load).
pub const REPLY: Duration = Duration::from_secs(90);

pub fn socket(dir: &Path) -> PathBuf {
    dir.join("browser.sock")
}

fn read_line(stream: impl Read) -> io::Result<Value> {
    let mut line = String::new();
    BufReader::new(stream.take(MAX_LINE)).read_line(&mut line)?;
    serde_json::from_str(&line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn write_line(mut stream: impl Write, value: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}

/// Sends `request` to the app's browser and returns its reply. Fails with `NotFound` or
/// `ConnectionRefused` when no app is listening.
pub fn request(dir: &Path, request: &Value, timeout: Duration) -> io::Result<Value> {
    request_at(&socket(dir), request, timeout)
}

/// [`request`] on the socket at `path` (the simulator's uses the same lines).
pub fn request_at(path: &Path, request: &Value, timeout: Duration) -> io::Result<Value> {
    let stream = transport::connect(path)?;
    stream.set_read_timeout(Some(timeout))?;
    write_line(&stream, request)?;
    read_line(&stream)
}

/// Listens on `browser.sock` in `dir` and answers each request with `handle` on a thread of its
/// own. Runs until the process ends; the socket is replaced by the next app that listens.
pub fn serve(dir: &Path, handle: impl Fn(Value) -> Value + Send + Sync + 'static) -> io::Result<()> {
    serve_at(dir, &socket(dir), "browser-socket", handle)
}

/// [`serve`] on the socket at `path` in `dir`, on a thread named `name`.
pub fn serve_at(dir: &Path, path: &Path, name: &str, handle: impl Fn(Value) -> Value + Send + Sync + 'static) -> io::Result<()> {
    transport::prepare_dir(dir)?;
    let listener: Listener = transport::listen(path, || Ok(()))?;
    let handle = Arc::new(handle);
    std::thread::Builder::new().name(name.into()).spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            if !transport::same_user(&stream) {
                continue;
            }
            let handle = handle.clone();
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let reply = match read_line(&stream) {
                    Ok(request) => handle(request),
                    Err(error) => json!({ "status": "failed", "message": format!("Bad request: {error}") }),
                };
                let _ = write_line(&stream, &reply);
            });
        }
    })?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_request_reaches_the_app_and_its_reply_comes_back() {
        let dir = tempfile::Builder::new().prefix("lfb").tempdir_in("/tmp").unwrap();
        let host = dir.path().join("h");
        assert!(request(&host, &json!({}), Duration::from_secs(1)).is_err(), "no app yet");
        serve(&host, |request| json!({ "status": "done", "echo": request["step"] })).unwrap();
        let reply = request(&host, &json!({ "step": "open" }), Duration::from_secs(5)).unwrap();
        assert_eq!(reply, json!({ "status": "done", "echo": "open" }));
    }
}
