//! The phone's links to its computers: one thread per paired computer owns that computer's
//! connection (loomfox-link's blocking `Link`) and answers requests in turn, so a slow computer
//! never holds up another or the screen. A lost connection is opened again on the next request.
//!
//! The computer allows a phone 60 requests in 10 seconds and closes a link that idles for 10
//! minutes; the app asks far less than that (see `app.rs`), and a closed link just reopens.

use std::sync::mpsc;
use std::thread;

use futures::channel::oneshot;
use loomfox_link::proto::Request;
use loomfox_link::{CallError, Failure, Keys, Link};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::keep::{self, Computer};

/// Why a request got no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The computer can't be reached: off, asleep, or on another network.
    Unreachable,
    /// The computer took the connection and turned this phone away: it may have signed the
    /// phone out, or be too busy just now.
    Refused,
    /// The computer answered no, in words ("That request was already answered.").
    Said(String),
}

struct Job {
    request: Request,
    reply: oneshot::Sender<Result<Value, Problem>>,
}

/// A paired computer and the thread that talks to it.
pub struct Mac {
    pub computer: Computer,
    jobs: mpsc::Sender<Job>,
}

impl Mac {
    pub fn start(computer: Computer, keys: Keys, phone: String) -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let kept = computer.clone();
        let spawned = thread::Builder::new().name(format!("link {}", computer.name)).spawn(move || {
            let mut link: Option<Link> = None;
            for job in inbox {
                let answer = ask(&mut link, &kept, &keys, &phone, job.request);
                let _ = job.reply.send(answer);
            }
        });
        if let Err(error) = spawned {
            log::error!("link: {error}");
        }
        Self { computer, jobs }
    }

    /// Asks `request`; the answer comes when the computer gives it.
    pub fn call(&self, request: Request) -> oneshot::Receiver<Result<Value, Problem>> {
        let (reply, answer) = oneshot::channel();
        if let Err(mpsc::SendError(job)) = self.jobs.send(Job { request, reply }) {
            let _ = job.reply.send(Err(Problem::Unreachable));
        }
        answer
    }

    /// Asks `request` and reads its answer as `T`.
    pub async fn ask<T: DeserializeOwned>(&self, request: Request) -> Result<T, Problem> {
        let value = self.call(request).await.unwrap_or(Err(Problem::Unreachable))?;
        serde_json::from_value(value).map_err(|error| Problem::Said(format!("The computer's answer didn't read: {error}")))
    }
}

/// Asks once over the open link, or over a new one; a link lost mid-request is opened again
/// once, since a computer's idle close looks the same from here.
fn ask(link: &mut Option<Link>, computer: &Computer, keys: &Keys, phone: &str, request: Request) -> Result<Value, Problem> {
    for _ in 0..2 {
        if link.is_none() {
            let mac_key = computer.mac_key().ok_or(Problem::Refused)?;
            match Link::connect(&computer.addrs, &mac_key, keys, phone) {
                Ok(opened) => {
                    keep::reached(&computer.key, opened.at());
                    *link = Some(opened);
                },
                Err(Failure::Refused) => return Err(Problem::Refused),
                // Turned away for a moment (too many phones connecting): not a phone it forgot.
                Err(Failure::Unreachable | Failure::Busy) => return Err(Problem::Unreachable),
                Err(Failure::Lost(why)) => {
                    log::warn!("link {}: {why}", computer.name);
                    return Err(Problem::Unreachable);
                },
            }
        }
        let Some(open) = link.as_mut() else { break };
        match open.call(request.clone()) {
            Ok(value) => return Ok(value),
            Err(CallError::Declined(why)) => return Err(Problem::Said(why)),
            Err(CallError::Lost(why)) => {
                log::info!("link {}: {why}; opening it again", computer.name);
                *link = None;
            },
        }
    }
    Err(Problem::Unreachable)
}
