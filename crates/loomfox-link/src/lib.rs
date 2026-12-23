//! The phone side of Loomfox's phone link: the wire format ([`proto`]), the pairing code a
//! phone scans ([`code`]), what the computer shows a phone ([`view`]) and a client that pairs and
//! talks to the computer ([`client`]).
//! See docs/BRIDGE.md.

pub mod client;
pub mod code;
pub mod proto;
pub mod view;
pub mod visible;

pub use client::{CallError, Failure, Keys, Link};
pub use code::PairCode;

#[cfg(test)]
mod testenv {
    #[test]
    fn tests_never_use_your_home_folder() {
        loomfox_testenv::assert_isolated();
    }
}
