//! The phone's links to its computers: one thread per paired computer owns that computer's
//! connection (loomfox-link's blocking `Link`) and answers requests in turn, so a slow computer
//! never holds up another or the screen. A lost connection is opened again on the next request.
//!
//! The computer allows a phone 60 requests in 10 seconds and closes a link that idles for 10
//! minutes; the app asks far less than that (see `app.rs`), and a closed link just reopens.
//!
//! The thread keeps the computer's routes up to date (the one that answered last first, and
//! the ones each `about` names), and moves a link that goes over Tailscale to the Wi-Fi once
//! the computer's LAN address works, between requests ([`Roam`]).

use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use futures::channel::oneshot;
use loomfox_link::proto::Request;
use loomfox_link::view::About;
use loomfox_link::{CallError, Failure, Keys, Link, Roam, Route};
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
    /// As it was kept when the app started: its key and name. Its routes live on the thread.
    pub computer: Computer,
    /// The route the open link goes over, None while there is none.
    over: Arc<Mutex<Option<Route>>>,
    jobs: mpsc::Sender<Job>,
}

/// What the thread holds: the link, the routes as they stand now, and the move to the Wi-Fi.
struct Conn {
    link: Option<Link>,
    computer: Computer,
    roam: Roam,
    over: Arc<Mutex<Option<Route>>>,
}

impl Mac {
    pub fn start(computer: Computer, keys: Keys, phone: String) -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let over = Arc::new(Mutex::new(None));
        let mut conn = Conn { link: None, computer: computer.clone(), roam: Roam::default(), over: over.clone() };
        let spawned = thread::Builder::new().name(format!("link {}", computer.name)).spawn(move || {
            for job in inbox {
                let answer = ask(&mut conn, &keys, &phone, job.request);
                *conn.over.lock().unwrap_or_else(|poison| poison.into_inner()) = conn.link.as_ref().map(|link| link.route().clone());
                let _ = job.reply.send(answer);
            }
        });
        if let Err(error) = spawned {
            log::error!("link: {error}");
        }
        Self { computer, over, jobs }
    }

    /// Whether the open link goes over Tailscale (a tailnet address or a MagicDNS name).
    pub fn over_tailnet(&self) -> bool {
        self.over.lock().unwrap_or_else(|poison| poison.into_inner()).as_ref().is_some_and(Route::tailnet)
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
fn ask(conn: &mut Conn, keys: &Keys, phone: &str, request: Request) -> Result<Value, Problem> {
    let Conn { link, computer, roam, .. } = conn;
    let mac_key = computer.mac_key().ok_or(Problem::Refused)?;
    // Between requests: a link over Tailscale moves to the Wi-Fi once the computer's LAN
    // address works (tried on a thread of its own, so this request never waits on it).
    if let Some(open) = link.as_ref()
        && let Some((near, about)) = roam.check(open, &computer.routes(), &mac_key, keys, phone)
    {
        noted(computer, near.route(), about.map(|about| about.routes));
        *link = Some(near);
    }
    let asked_about = matches!(request, Request::About {});
    for _ in 0..2 {
        if link.is_none() {
            match Link::connect(&computer.routes(), &mac_key, keys, phone) {
                Ok(opened) => {
                    noted(computer, opened.route(), None);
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
            Ok(value) => {
                if asked_about && let Ok(about) = serde_json::from_value::<About>(value.clone()) {
                    let route = open.route().clone();
                    noted(computer, &route, Some(about.routes));
                }
                return Ok(value);
            },
            Err(CallError::Declined(why)) => return Err(Problem::Said(why)),
            Err(CallError::Lost(why)) => {
                log::info!("link {}: {why}; opening it again", computer.name);
                *link = None;
            },
        }
    }
    Err(Problem::Unreachable)
}

/// Takes in `learned` (an about's routes) and notes that `worked` worked, so it is tried first
/// next time; kept when anything changed.
fn noted(computer: &mut Computer, worked: &Route, learned: Option<Vec<String>>) {
    let learned = learned.is_some_and(|routes| computer.learn(&routes));
    if computer.worked(worked) || learned {
        keep::set_routes(&computer.key, &computer.routes());
    }
}
