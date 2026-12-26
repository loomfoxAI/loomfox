//! The computers this phone is paired with, and what they last said. One connection per
//! computer, each used from a background thread; what waits on you is asked for every few
//! seconds and merged across them, since Needs you shows every company on every computer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{Context, Image, ImageFormat, Task};
use loomfox_link::proto::Request;
use loomfox_link::view::{About, CompanyView, NeedView, NEEDS, Portrait};
use loomfox_link::{CallError, Failure, Keys, Link, Roam, Route};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::keep::{self, Paired};

/// The phone's name, as the computer's Settings › Phones shows it.
pub const PHONE_NAME: &str = "iPhone";

/// How often what waits on you is asked for.
const POLL: Duration = Duration::from_secs(3);

/// Whether a computer can be reached now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    Connecting,
    Connected,
    /// Not on this Wi-Fi or Tailscale, asleep, or Loomfox closed there.
    Unreachable,
    /// It doesn't know this phone any more: signed out there, or its key changed.
    Refused,
}

/// One paired computer.
pub struct Computer {
    pub paired: Paired,
    pub reach: Reach,
    /// The revision it speaks, once it said (1 when it doesn't know `about`).
    pub revision: Option<u32>,
    pub companies: Vec<CompanyView>,
    pub needs: Vec<NeedView>,
    link: Arc<Mutex<Conn>>,
}

/// A computer's connection, used from one background thread at a time: the link, the routes
/// it is reached by (kept up to date as they change) and the move to the Wi-Fi.
struct Conn {
    link: Option<Link>,
    paired: Paired,
    roam: Roam,
}

impl Computer {
    fn new(paired: Paired) -> Self {
        let conn = Conn { link: None, paired: paired.clone(), roam: Roam::default() };
        Self { paired, reach: Reach::Connecting, revision: None, companies: Vec::new(), needs: Vec::new(), link: Arc::new(Mutex::new(conn)) }
    }

    /// Whether it is too old for a request the phone makes (before `NEEDS`).
    pub fn outdated(&self) -> bool {
        self.revision.is_some_and(|revision| revision < NEEDS)
    }
}

/// What you decided on the phone, kept so the item reads as answered once it leaves the list.
#[derive(Clone, Debug)]
pub struct Decision {
    pub word: &'static str,
    /// When, on the phone's clock ("9:42").
    pub at: String,
}

pub struct Hub {
    pub computers: Vec<Computer>,
    /// The company Chats and Tasks show: its computer's key and the company's key.
    pub place: Option<(String, String)>,
    /// When you last read each channel and DM ([`read_key`]).
    marks: HashMap<String, u64>,
    keys: Option<Keys>,
    decided: HashMap<String, Decision>,
    portraits: HashMap<(String, String), Option<Arc<Image>>>,
    _poll: Task<()>,
}

/// A need's key, the same across polls: the computer it is on (two computers may each have a
/// company `me/oc` with a command #1), its kind, company and number or id.
pub fn need_key(computer: &str, need: &NeedView) -> String {
    let item = match need {
        // The exact call too: a request whose command changed is another need.
        NeedView::Command { company, n, hash, .. } => format!("command:{company}:{n}:{hash}"),
        NeedView::Folder { company, n, .. } => format!("folder:{company}:{n}"),
        NeedView::Message { company, id, .. } => format!("mail:{company}:{id}"),
        NeedView::OnMac { company, n, what, from_id, .. } => format!("mac:{company}:{what}:{n}:{from_id}"),
    };
    format!("{computer}|{item}")
}

impl Hub {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let keys = keep::keys().map_err(|error| eprintln!("keys: {error}")).ok();
        // The Simulator has no camera: a debug build pairs another computer from a code it is
        // handed, as pairing does for the first.
        #[cfg(debug_assertions)]
        if let (Ok(text), Some(keys)) = (std::env::var("LOOMFOX_TEST_PAIR_CODE"), keys.as_ref())
            && let Ok(code) = loomfox_link::PairCode::parse(&text)
            && !keep::computers().iter().any(|each| each.key == loomfox_link::code::hex(&code.mac_key))
            && let Ok((link, _)) = Link::pair(&code, keys, PHONE_NAME)
        {
            let _ = keep::set_paired(Paired::from_code(&code, link.route()));
        }
        let poll = cx.spawn(async move |this, cx| {
            let mut round: u32 = 0;
            loop {
                let Ok(asks) = this.update(cx, |this, cx| this.poll(round, cx)) else { break };
                for ask in asks {
                    ask.await;
                }
                round = round.wrapping_add(1);
                cx.background_executor().timer(POLL).await;
            }
        });
        Self { computers: keep::computers().into_iter().map(Computer::new).collect(), place: keep::place(), marks: keep::read_marks(), keys, decided: HashMap::new(), portraits: HashMap::new(), _poll: poll }
    }

    fn poll(&mut self, round: u32, cx: &mut Context<Self>) -> Vec<Task<()>> {
        let mut asks = Vec::new();
        for ix in 0..self.computers.len() {
            let key = self.computers[ix].paired.key.clone();
            // Asked again now and then too: its answer names the routes it has now (Tailscale
            // turned on there since), which the link keeps.
            if self.computers[ix].revision.is_none() || round.is_multiple_of(10) {
                let about = self.ask::<About>(&key, Request::About {}, cx);
                let key = key.clone();
                asks.push(cx.spawn(async move |this, cx| {
                    let revision = match about.await {
                        Ok(about) => Some(about.revision),
                        // A computer before revision 2 doesn't know `about`.
                        Err(Asked::Declined(_)) => Some(1),
                        Err(_) => None,
                    };
                    this.update(cx, |this, cx| {
                        // Asked again now and then: a try that got no answer keeps what it said.
                        if let Some(computer) = this.computer_mut(&key)
                            && revision.is_some()
                        {
                            computer.revision = revision;
                        }
                        cx.notify();
                    })
                    .ok();
                }));
            }
            if round.is_multiple_of(10) || self.computers[ix].companies.is_empty() {
                let companies = self.ask::<Vec<CompanyView>>(&key, Request::Companies {}, cx);
                let key = key.clone();
                asks.push(cx.spawn(async move |this, cx| {
                    if let Ok(companies) = companies.await {
                        this.update(cx, |this, cx| {
                            if let Some(computer) = this.computer_mut(&key) {
                                computer.companies = companies;
                            }
                            cx.notify();
                        })
                        .ok();
                    }
                }));
            }
            let needs = self.ask::<Vec<NeedView>>(&key, Request::Needs {}, cx);
            asks.push(cx.spawn(async move |this, cx| {
                if let Ok(needs) = needs.await {
                    this.update(cx, |this, cx| {
                        if let Some(computer) = this.computer_mut(&key)
                            && computer.needs != needs
                        {
                            computer.needs = needs;
                            cx.notify();
                        }
                    })
                    .ok();
                }
            }));
        }
        asks
    }

    /// Every company on every computer, with its computer's key.
    pub fn companies(&self) -> Vec<(String, CompanyView)> {
        self.computers.iter().flat_map(|computer| computer.companies.iter().map(|company| (computer.paired.key.clone(), company.clone()))).collect()
    }

    /// The company Chats and Tasks show: the one picked, else the first there is.
    pub fn current(&self) -> Option<(String, CompanyView)> {
        let all = self.companies();
        self.place
            .as_ref()
            .and_then(|(computer, key)| all.iter().find(|(at, company)| at == computer && &company.key == key).cloned())
            .or_else(|| all.into_iter().next())
    }

    pub fn pick(&mut self, computer: &str, company: &str, cx: &mut Context<Self>) {
        self.place = Some((computer.to_string(), company.to_string()));
        keep::set_place(computer, company);
        cx.notify();
    }

    /// How many of `arrivals` came after you last read `key`. Seen for the first time, it
    /// counts as read up to now, so a fresh phone doesn't light up with old messages.
    pub fn unread(&mut self, key: &str, arrivals: &[u64]) -> usize {
        let mark = *self.marks.entry(key.to_string()).or_insert_with(|| arrivals.iter().copied().max().unwrap_or(0));
        arrivals.iter().filter(|at| **at > mark).count()
    }

    /// Whether you set the proposal `key` aside (Not now).
    pub fn is_aside(&self, key: &str) -> bool {
        self.marks.contains_key(key)
    }

    /// Not now on a proposal: it stays in the conversation, without its card.
    pub fn set_aside(&mut self, key: &str, cx: &mut Context<Self>) {
        self.marks.insert(key.to_string(), crate::style::now());
        keep::set_read_marks(&self.marks);
        cx.notify();
    }

    /// You read `key` up to its newest arrival.
    pub fn mark_read(&mut self, key: &str, arrivals: &[u64], cx: &mut Context<Self>) {
        let newest = arrivals.iter().copied().max().unwrap_or(0).max(crate::style::now());
        if self.marks.get(key).is_none_or(|mark| *mark < newest) {
            self.marks.insert(key.to_string(), newest);
            keep::set_read_marks(&self.marks);
            cx.notify();
        }
    }

    pub fn computer(&self, key: &str) -> Option<&Computer> {
        self.computers.iter().find(|each| each.paired.key == key)
    }

    fn computer_mut(&mut self, key: &str) -> Option<&mut Computer> {
        self.computers.iter_mut().find(|each| each.paired.key == key)
    }

    /// Every need on every computer, newest first, with the computer it is on.
    pub fn needs(&self) -> Vec<(String, NeedView)> {
        let mut all: Vec<(String, NeedView)> = self.computers.iter().flat_map(|computer| computer.needs.iter().map(|need| (computer.paired.key.clone(), need.clone()))).collect();
        all.sort_by(|a, b| b.1.asked().cmp(a.1.asked()));
        all
    }

    pub fn decided(&self, computer: &str, need: &NeedView) -> Option<&Decision> {
        self.decided.get(&need_key(computer, need))
    }

    pub fn decide(&mut self, computer: &str, need: &NeedView, word: &'static str, cx: &mut Context<Self>) {
        self.decided.insert(need_key(computer, need), Decision { word, at: crate::style::clock_at(crate::style::now()) });
        cx.notify();
    }

    /// A bot's portrait, asked for the first time it is shown.
    pub fn portrait(&mut self, computer: &str, company: &str, bot: &str, cx: &mut Context<Self>) -> Option<Arc<Image>> {
        if bot.is_empty() {
            return None;
        }
        let key = (format!("{computer}/{company}"), bot.to_string());
        if let Some(kept) = self.portraits.get(&key) {
            return kept.clone();
        }
        // Asked once; a computer before revision 2 has no portraits to give.
        self.portraits.insert(key.clone(), None);
        if self.computer(computer).is_none_or(|each| each.outdated()) {
            return None;
        }
        let asked = self.ask::<Option<Portrait>>(computer, Request::Portrait { company: company.into(), bot: bot.into() }, cx);
        cx.spawn(async move |this, cx| {
            let Ok(Some(portrait)) = asked.await else { return };
            let Some(bytes) = decode64(&portrait.data) else { return };
            let format = match portrait.ext.as_str() {
                "png" => ImageFormat::Png,
                "jpg" | "jpeg" => ImageFormat::Jpeg,
                "webp" => ImageFormat::Webp,
                _ => return,
            };
            this.update(cx, |this, cx| {
                this.portraits.insert(key, Some(Arc::new(Image::from_bytes(format, bytes))));
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
    }

    /// Asks computer `key` and reads the answer as `T`.
    pub fn ask<T: DeserializeOwned + Send + 'static>(&mut self, key: &str, request: Request, cx: &mut Context<Self>) -> Task<Result<T, Asked>> {
        let call = self.call(key, request, cx);
        cx.background_executor().spawn(async move { call.await.and_then(|value| serde_json::from_value(value).map_err(|error| Asked::Lost(error.to_string()))) })
    }

    /// Asks computer `key`, connecting first if need be, and notes whether it could be reached.
    pub fn call(&mut self, key: &str, request: Request, cx: &mut Context<Self>) -> Task<Result<Value, Asked>> {
        let (Some(computer), Some(keys)) = (self.computer(key), self.keys.clone()) else {
            return Task::ready(Err(Asked::Lost("That computer isn't paired.".into())));
        };
        let link = computer.link.clone();
        let answer = cx.background_executor().spawn(async move { call_blocking(&link, &keys, request) });
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let (reach, answer) = answer.await;
            this.update(cx, |this, cx| {
                if let Some(computer) = this.computer_mut(&key)
                    && computer.reach != reach
                {
                    computer.reach = reach;
                    // What waits there can't be answered from here until it is back.
                    if matches!(reach, Reach::Unreachable | Reach::Refused) {
                        computer.needs.clear();
                    }
                    cx.notify();
                }
            })
            .ok();
            answer
        })
    }

    /// Signs this phone out of computer `key` and forgets it here.
    pub fn sign_out(&mut self, key: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let signed_out = self.call(key, Request::SignOut {}, cx);
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let answer = signed_out.await;
            // Only the computer's own answer, over the paired link, says it forgot this phone.
            match answer {
                Ok(_) => {},
                Err(Asked::Refused) => {
                    let name = this.read_with(cx, |this, _| this.computer(&key).map(|each| each.paired.name.clone())).ok().flatten().unwrap_or_else(|| "that computer".into());
                    return Err(format!("{name} didn’t confirm it removed this phone. Remove it in Settings › Phones on {name}."));
                },
                Err(Asked::Declined(why)) | Err(Asked::Lost(why)) => return Err(why),
                Err(Asked::Unreachable) => return Err("Can’t reach that computer to sign out. Try again when it’s on.".into()),
            }
            keep::forget(&key)?;
            this.update(cx, |this, cx| {
                this.computers.retain(|each| each.paired.key != key);
                cx.notify();
            })
            .ok();
            Ok(())
        })
    }
}

/// The key a channel's or DM's last read is kept under.
pub fn read_key(computer: &str, company: &str, what: &str) -> String {
    format!("{computer}|{company}|{what}")
}

/// Why a request got no answer.
#[derive(Clone, Debug)]
pub enum Asked {
    /// The computer said no, in words to show.
    Declined(String),
    Unreachable,
    Refused,
    Lost(String),
}

impl Asked {
    /// In words for the screen.
    pub fn words(&self, computer: &str) -> String {
        match self {
            Asked::Declined(why) | Asked::Lost(why) => why.clone(),
            Asked::Unreachable => format!("Can’t reach {computer}. Check that this phone is on the same Wi-Fi or Tailscale."),
            Asked::Refused => format!("{computer} doesn’t know this phone any more. Pair again from Settings › Phones there."),
        }
    }
}

/// One request on the computer's link, connecting (again) when there is none or it broke.
fn call_blocking(conn: &Mutex<Conn>, keys: &Keys, request: Request) -> (Reach, Result<Value, Asked>) {
    let mut conn = conn.lock().unwrap_or_else(|poison| poison.into_inner());
    let Conn { link, paired, roam } = &mut *conn;
    let Some(mac_key) = paired.mac_key() else { return (Reach::Refused, Err(Asked::Refused)) };
    // Between requests: a link over Tailscale moves to the Wi-Fi once the computer's LAN
    // address works (tried on a thread of its own, so this request never waits on it).
    if let Some(open) = link.as_ref()
        && let Some((near, about)) = roam.check(open, &paired.routes(), &mac_key, keys, PHONE_NAME)
    {
        noted(paired, near.route(), about.map(|about| about.routes));
        *link = Some(near);
    }
    let asked_about = matches!(request, Request::About {});
    for attempt in 0..2 {
        if link.is_none() {
            match Link::connect(&paired.routes(), &mac_key, keys, PHONE_NAME) {
                Ok(open) => {
                    noted(paired, open.route(), None);
                    *link = Some(open);
                },
                // Turned away for a moment (too many phones connecting): not a phone it forgot.
                Err(Failure::Unreachable | Failure::Busy) => return (Reach::Unreachable, Err(Asked::Unreachable)),
                Err(Failure::Refused) => return (Reach::Refused, Err(Asked::Refused)),
                Err(Failure::Lost(why)) => return (Reach::Unreachable, Err(Asked::Lost(why))),
            }
        }
        let open = link.as_mut().expect("connected above");
        match open.call(request.clone()) {
            Ok(value) => {
                if asked_about && let Ok(about) = serde_json::from_value::<About>(value.clone()) {
                    let route = open.route().clone();
                    noted(paired, &route, Some(about.routes));
                }
                return (Reach::Connected, Ok(value));
            },
            Err(CallError::Declined(why)) => return (Reach::Connected, Err(Asked::Declined(why))),
            // A link idle too long was closed: connect again once.
            Err(CallError::Lost(why)) => {
                *link = None;
                if attempt == 1 {
                    return (Reach::Unreachable, Err(Asked::Lost(why)));
                }
            },
        }
    }
    (Reach::Unreachable, Err(Asked::Unreachable))
}

/// Takes in `learned` (an about's routes) and notes that `worked` worked, so it is tried first
/// next time; kept when anything changed.
fn noted(paired: &mut Paired, worked: &Route, learned: Option<Vec<String>>) {
    let learned = learned.is_some_and(|routes| paired.learn(&routes));
    if paired.worked(worked) || learned {
        keep::set_routes(&paired.key, &paired.routes());
    }
}

/// Standard base64, as the computer sends portraits.
fn decode64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|c| *c != b'=' && !c.is_ascii_whitespace()) {
        acc = (acc << 6) | u32::from(value(c)?);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}
