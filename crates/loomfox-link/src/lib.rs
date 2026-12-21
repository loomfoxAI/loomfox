//! The phone side of Loomfox's phone link: the wire format ([`proto`]), the pairing code a
//! phone scans ([`code`]) and a client that pairs and talks to the computer ([`client`]).
//! See docs/BRIDGE.md.

pub mod client;
pub mod code;
pub mod proto;

pub use client::{CallError, Failure, Keys, Link};
pub use code::PairCode;
