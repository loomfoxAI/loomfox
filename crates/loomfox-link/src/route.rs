//! Where a phone can reach a computer: its addresses and MagicDNS names, the order they are
//! tried in, and the computer as the phone keeps it between launches.
//!
//! A route only decides where to connect. Who answers is the computer's pinned key, which the
//! Noise handshake checks on every route alike.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::mpsc;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::code::{PairCode, host_route, unhex32};

/// At most this many LAN addresses kept per computer: a phone that moved between many networks
/// drops the ones it heard of longest ago.
pub const MAX_LAN: usize = 8;
/// At most this many tailnet addresses kept per computer.
pub const MAX_TAILNET: usize = 4;
/// At most this many MagicDNS names kept per computer.
pub const MAX_HOSTS: usize = 4;

/// How long a name gets to resolve, and how many of its addresses are dialled. The system's
/// resolver has no timeout of its own, and a name can resolve to any number of addresses.
const RESOLVE_WITHIN: Duration = Duration::from_secs(2);
const MAX_RESOLVED: usize = 4;

/// How long a LAN address gets to take the connection: one on the Wi-Fi you are on answers
/// at once, and a phone away from it shouldn't wait long on each.
const CONNECT_LAN: Duration = Duration::from_secs(2);
/// How long a tailnet address or a MagicDNS name gets.
const CONNECT_FAR: Duration = Duration::from_secs(4);

/// One way to reach a computer: an address, or a MagicDNS name and port.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Addr(SocketAddr),
    /// `name:port`, as [`host_route`] spells it.
    Host(String),
}

impl Route {
    /// `192.168.1.20:7468`, `[fd7a:115c:a1e0::1]:7468` or `studio.tail1234.ts.net:7468`; None
    /// for anything else.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        match text.parse::<SocketAddr>() {
            Ok(at) => Some(Route::Addr(at)),
            Err(_) => host_route(text).map(Route::Host),
        }
    }

    /// Whether it goes over Tailscale: a tailnet address (100.64/10, fd7a:115c:a1e0::/48) or a
    /// MagicDNS name.
    pub fn tailnet(&self) -> bool {
        match self {
            Route::Addr(at) => is_tailnet(at.ip()),
            Route::Host(_) => true,
        }
    }

    /// Whether it is an address on a local network (not a tailnet one).
    pub fn lan(&self) -> bool {
        matches!(self, Route::Addr(at) if !is_tailnet(at.ip()))
    }

    /// The order routes are tried in after the one that worked last: LAN, tailnet, names.
    fn rank(&self) -> u8 {
        match self {
            Route::Addr(at) if !is_tailnet(at.ip()) => 0,
            Route::Addr(_) => 1,
            Route::Host(_) => 2,
        }
    }

    /// How long each address gets to take the connection.
    pub(crate) fn patience(&self) -> Duration {
        if self.lan() { CONNECT_LAN } else { CONNECT_FAR }
    }

    /// The addresses to dial: itself, or what the name resolves to now (none when it doesn't).
    pub(crate) fn resolve(&self) -> Vec<SocketAddr> {
        match self {
            Route::Addr(at) => vec![*at],
            Route::Host(host) => {
                let host = host.clone();
                resolve_with(move || host.to_socket_addrs().map(|addrs| addrs.take(MAX_RESOLVED).collect()).unwrap_or_default(), RESOLVE_WITHIN)
            },
        }
    }
}

/// Runs `look` on a thread of its own and takes its first [`MAX_RESOLVED`] addresses, or none
/// when it hasn't answered within `within` (the thread is left to finish by itself).
fn resolve_with(look: impl FnOnce() -> Vec<SocketAddr> + Send + 'static, within: Duration) -> Vec<SocketAddr> {
    let (send, receive) = mpsc::channel();
    let started = std::thread::Builder::new().name("loomfox-resolve".into()).spawn(move || {
        let _ = send.send(look());
    });
    if started.is_err() {
        return Vec::new();
    }
    let mut addrs = receive.recv_timeout(within).unwrap_or_default();
    addrs.truncate(MAX_RESOLVED);
    addrs
}

impl From<SocketAddr> for Route {
    fn from(at: SocketAddr) -> Self {
        Route::Addr(at)
    }
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Route::Addr(at) => at.fmt(f),
            Route::Host(host) => f.write_str(host),
        }
    }
}

impl std::str::FromStr for Route {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        Route::parse(text).ok_or_else(|| format!("not an address or a host name and port: {text}"))
    }
}

impl Serialize for Route {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Route {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Route::parse(&text).ok_or_else(|| serde::de::Error::custom(format!("not a route: {text}")))
    }
}

/// Tailscale hands out 100.64.0.0/10 and fd7a:115c:a1e0::/48.
pub fn is_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 100 && (64..128).contains(&b)
        },
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

/// The order to try `routes` in: the first (the one that worked last) first, then LAN
/// addresses, tailnet addresses and MagicDNS names, each in the order kept. Repeats go.
pub fn dial_order(routes: &[Route]) -> Vec<Route> {
    let mut out: Vec<Route> = Vec::with_capacity(routes.len());
    for route in routes {
        if !out.contains(route) {
            out.push(route.clone());
        }
    }
    if out.len() > 1 {
        out[1..].sort_by_key(Route::rank);
    }
    out
}

/// `kept` with `learned` (what the computer says now) in: the first kept route stays first,
/// then what was learned, then the rest kept, at most [`MAX_LAN`], [`MAX_TAILNET`] and
/// [`MAX_HOSTS`] of each kind, so many old LAN addresses never push out a tailnet route.
pub fn merge(kept: &[Route], learned: &[Route]) -> Vec<Route> {
    let mut all: Vec<&Route> = Vec::with_capacity(kept.len() + learned.len());
    for route in kept.iter().take(1).chain(learned).chain(kept.iter().skip(1)) {
        if !all.contains(&route) {
            all.push(route);
        }
    }
    let mut counts = [0usize; 3];
    let caps = [MAX_LAN, MAX_TAILNET, MAX_HOSTS];
    all.into_iter()
        .filter(|route| {
            let kind = usize::from(route.rank());
            counts[kind] += 1;
            counts[kind] <= caps[kind]
        })
        .cloned()
        .collect()
}

/// A computer the phone is paired with, as both phone apps keep it. The fields of the first
/// builds (`key`, `name`, `addrs`) stay as they were, so a pairing kept by an older build loads,
/// and an older build still reads `addrs` from a newer one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paired {
    /// Its public key, hex: pinned at pairing, like `known_hosts`.
    pub key: String,
    pub name: String,
    /// Its addresses, the one that worked last first.
    pub addrs: Vec<SocketAddr>,
    /// Its MagicDNS names, `name:port`. One that doesn't read as a name is left out.
    #[serde(default, deserialize_with = "hosts", skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// The route that worked last, when it is a name (an address that did is `addrs[0]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

fn hosts<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    Ok(Vec::<String>::deserialize(deserializer)?.iter().filter_map(|host| host_route(host)).collect())
}

impl Paired {
    /// What a pairing over `worked` with `code` keeps.
    pub fn from_code(code: &PairCode, worked: &Route) -> Self {
        let mut paired = Paired { key: crate::code::hex(&code.mac_key), name: code.name.clone(), addrs: Vec::new(), hosts: Vec::new(), last: None };
        paired.set_routes(&merge(std::slice::from_ref(worked), &code.routes()));
        paired
    }

    /// The key the computer proves itself with.
    pub fn mac_key(&self) -> Option<[u8; 32]> {
        unhex32(&self.key)
    }

    /// Every route kept, the one that worked last first, in [`dial_order`].
    pub fn routes(&self) -> Vec<Route> {
        let last = self.last.as_deref().and_then(host_route).map(Route::Host).filter(|last| matches!(last, Route::Host(host) if self.hosts.contains(host)));
        let all: Vec<Route> = last.into_iter().chain(self.addrs.iter().copied().map(Route::Addr)).chain(self.hosts.iter().cloned().map(Route::Host)).collect();
        dial_order(&all)
    }

    /// Keeps `routes`, the first as the one that worked last.
    pub fn set_routes(&mut self, routes: &[Route]) {
        self.addrs = routes.iter().filter_map(|route| if let Route::Addr(at) = route { Some(*at) } else { None }).collect();
        self.hosts = routes.iter().filter_map(|route| if let Route::Host(host) = route { Some(host.clone()) } else { None }).collect();
        self.last = match routes.first() {
            Some(Route::Host(host)) => Some(host.clone()),
            _ => None,
        };
    }

    /// Notes that `route` worked, so it is tried first next time. True when anything changed.
    pub fn worked(&mut self, route: &Route) -> bool {
        let before = self.clone();
        self.set_routes(&merge(std::slice::from_ref(route), &self.routes()));
        *self != before
    }

    /// Takes in the routes the computer says it has now (`About::routes`). True when anything
    /// changed.
    pub fn learn(&mut self, routes: &[String]) -> bool {
        let learned: Vec<Route> = routes.iter().filter_map(|route| Route::parse(route)).collect();
        if learned.is_empty() {
            return false;
        }
        let before = self.clone();
        self.set_routes(&merge(&self.routes(), &learned));
        *self != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(text: &str) -> Route {
        Route::parse(text).unwrap()
    }

    #[test]
    fn routes_read_and_write_as_text() {
        for text in ["192.168.1.20:7468", "[fd7a:115c:a1e0::1]:7468", "studio.tail1234.ts.net:7468"] {
            assert_eq!(route(text).to_string(), text);
            assert_eq!(serde_json::to_string(&route(text)).unwrap(), format!("\"{text}\""));
            assert_eq!(serde_json::from_str::<Route>(&format!("\"{text}\"")).unwrap(), route(text));
        }
        assert_eq!(route("Studio.Tail1234.ts.net:7468"), Route::Host("studio.tail1234.ts.net:7468".into()));
        for bad in ["", "nowhere", "a.b:0", "user@a.b:1", "a.b/c:1", "1.2.3.4"] {
            assert_eq!(Route::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn tailnet_routes_are_told_from_lan_ones() {
        assert!(route("192.168.1.20:7468").lan());
        assert!(!route("192.168.1.20:7468").tailnet());
        assert!(route("100.101.102.103:7468").tailnet());
        // 100.64/10 only: 100.128.0.1 is not Tailscale's.
        assert!(route("100.128.0.1:7468").lan());
        assert!(route("[fd7a:115c:a1e0::1]:7468").tailnet());
        assert!(route("studio.tail1234.ts.net:7468").tailnet());
        assert!(!route("studio.tail1234.ts.net:7468").lan());
    }

    #[test]
    fn the_route_that_worked_last_goes_first_then_lan_tailnet_names() {
        let all = [route("studio.tail1234.ts.net:7468"), route("100.101.102.103:7468"), route("192.168.1.20:7468"), route("10.0.0.5:7468"), route("[fd7a:115c:a1e0::1]:7468"), route("10.0.0.5:7468")];
        assert_eq!(
            dial_order(&all),
            vec![route("studio.tail1234.ts.net:7468"), route("192.168.1.20:7468"), route("10.0.0.5:7468"), route("100.101.102.103:7468"), route("[fd7a:115c:a1e0::1]:7468")]
        );
        assert!(dial_order(&[]).is_empty());
    }

    #[test]
    fn learned_routes_join_and_old_lan_addresses_never_push_out_tailnet_ones() {
        let kept = vec![route("192.168.1.20:7468"), route("100.101.102.103:7468")];
        let merged = merge(&kept, &[route("studio.tail1234.ts.net:7468"), route("192.168.1.20:7468")]);
        assert_eq!(merged, vec![route("192.168.1.20:7468"), route("studio.tail1234.ts.net:7468"), route("100.101.102.103:7468")]);

        // Many networks later: the newest LAN addresses stay, the oldest go, and the tailnet
        // route is still there.
        let mut kept = kept;
        for n in 0..20 {
            kept = merge(&kept, &[route(&format!("10.0.0.{n}:7468"))]);
        }
        assert!(kept.contains(&route("100.101.102.103:7468")));
        assert_eq!(kept[0], route("192.168.1.20:7468"), "the one that worked last stays first");
        assert_eq!(kept.iter().filter(|each| each.lan()).count(), MAX_LAN);
        assert!(kept.contains(&route("10.0.0.19:7468")));
        assert!(!kept.contains(&route("10.0.0.0:7468")));
    }

    #[test]
    fn a_pairing_kept_by_an_older_build_still_loads() {
        // As both apps kept a computer before revision 6 (iOS's single `paired-computer` item
        // is one of these too).
        let old = r#"{"key":"0101010101010101010101010101010101010101010101010101010101010101","name":"MacBook Pro","addrs":["192.168.1.20:7468"]}"#;
        let paired: Paired = serde_json::from_str(old).unwrap();
        assert_eq!(paired.mac_key(), Some([1u8; 32]));
        assert_eq!(paired.routes(), vec![route("192.168.1.20:7468")]);
        assert!(paired.hosts.is_empty() && paired.last.is_none());
        let list: Vec<Paired> = serde_json::from_str(&format!("[{old},{old}]")).unwrap();
        assert_eq!(list.len(), 2);
        // Written back with nothing new, it reads as before to an older build too.
        assert_eq!(serde_json::to_string(&paired).unwrap(), old);
    }

    #[test]
    fn a_kept_name_that_doesnt_read_is_left_out_not_the_pairing() {
        let text = r#"{"key":"01","name":"MacBook Pro","addrs":[],"hosts":["studio.tail1234.ts.net:7468","bad name:1"],"last":"nowhere"}"#;
        let paired: Paired = serde_json::from_str(text).unwrap();
        assert_eq!(paired.hosts, vec!["studio.tail1234.ts.net:7468".to_string()]);
        assert_eq!(paired.routes(), vec![route("studio.tail1234.ts.net:7468")]);
    }

    #[test]
    fn a_name_that_worked_is_kept_first_and_learned_routes_are_kept() {
        let mut paired: Paired = serde_json::from_str(r#"{"key":"01","name":"MacBook Pro","addrs":["192.168.1.20:7468"]}"#).unwrap();
        assert!(paired.learn(&["studio.tail1234.ts.net:7468".into(), "100.101.102.103:7468".into(), "garbage".into()]));
        assert!(!paired.learn(&["studio.tail1234.ts.net:7468".into()]), "nothing new");
        assert!(!paired.learn(&[]));
        assert!(paired.worked(&route("studio.tail1234.ts.net:7468")));
        assert!(!paired.worked(&route("studio.tail1234.ts.net:7468")));
        let again: Paired = serde_json::from_str(&serde_json::to_string(&paired).unwrap()).unwrap();
        assert_eq!(again.routes(), vec![route("studio.tail1234.ts.net:7468"), route("192.168.1.20:7468"), route("100.101.102.103:7468")]);
        assert!(paired.worked(&route("192.168.1.20:7468")));
        assert_eq!(paired.last, None);
        assert_eq!(paired.routes()[0], route("192.168.1.20:7468"));
    }

    #[test]
    fn a_pairing_keeps_the_route_that_worked_then_the_codes() {
        let key = "01".repeat(32);
        let code = PairCode::parse(&format!("loomfox://pair?v=1&key={key}&token=a&at=192.168.1.20%3A7468%2C100.101.102.103%3A7468&dns=studio.tail1234.ts.net%3A7468")).unwrap();
        let paired = Paired::from_code(&code, &route("100.101.102.103:7468"));
        assert_eq!(paired.key, key);
        assert_eq!(paired.addrs, vec!["100.101.102.103:7468".parse().unwrap(), "192.168.1.20:7468".parse().unwrap()]);
        assert_eq!(paired.hosts, vec!["studio.tail1234.ts.net:7468".to_string()]);
        assert_eq!(paired.routes(), vec![route("100.101.102.103:7468"), route("192.168.1.20:7468"), route("studio.tail1234.ts.net:7468")]);
    }

    #[test]
    fn a_name_resolves_to_a_few_addresses_in_time_or_none() {
        let many: Vec<SocketAddr> = (1..=20).map(|n| SocketAddr::from(([192, 168, 1, n], 7468))).collect();
        let given = many.clone();
        assert_eq!(resolve_with(move || given, RESOLVE_WITHIN), many[..MAX_RESOLVED].to_vec());
        let started = std::time::Instant::now();
        let stuck = resolve_with(
            || {
                std::thread::sleep(Duration::from_secs(5));
                vec![SocketAddr::from(([192, 168, 1, 1], 7468))]
            },
            Duration::from_millis(200),
        );
        assert!(stuck.is_empty());
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        assert!(!Route::Host("localhost:7468".into()).resolve().is_empty());
        assert!(Route::Host("localhost:7468".into()).resolve().len() <= MAX_RESOLVED);
    }
}
