//! The simulator's socket: the app listens on `simulator.sock` in [`crate::dir`] (same rules as
//! the browser's: 0600, peers of another user dropped), and `loomfox simulator …` asks it for a
//! step. One JSON line in, one JSON line back per connection.
//!
//! Request: `{"company", "worker", "task", "project", "dir", "step", "device", "why", "args"}`.
//! Reply: `{"status": "done" | "waiting" | "refused" | "failed", "message", "approval", ...}`.
//! The app applies `loomfox_core::simulator::gate` to every step: the command only carries it.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

/// How long `loomfox simulator` waits for the app: a build and install can take minutes.
pub const REPLY: Duration = Duration::from_secs(900);

pub fn socket(dir: &Path) -> PathBuf {
    dir.join("simulator.sock")
}

pub fn request(dir: &Path, request: &Value, timeout: Duration) -> io::Result<Value> {
    crate::browser::request_at(&socket(dir), request, timeout)
}

pub fn serve(dir: &Path, handle: impl Fn(Value) -> Value + Send + Sync + 'static) -> io::Result<()> {
    crate::browser::serve_at(dir, &socket(dir), "simulator-socket", handle)
}

#[cfg(all(test, unix))]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_step_reaches_the_app_on_its_own_socket() {
        let dir = tempfile::Builder::new().prefix("lfs").tempdir_in("/tmp").unwrap();
        let host = dir.path().join("h");
        serve(&host, |request| json!({ "status": "done", "step": request["step"] })).unwrap();
        assert_eq!(request(&host, &json!({ "step": "tap" }), Duration::from_secs(5)).unwrap(), json!({ "status": "done", "step": "tap" }));
        assert!(crate::browser::request(&host, &json!({}), Duration::from_secs(1)).is_err(), "not the browser's socket");
    }
}
