//! The privileged daemon. It drives the state machine of `ekorre-core` with the network code of
//! `ekorre-net`, and serves the local socket.
//!
//! `docs/ARCHITECTURE.md`, sections 5 and 6.7, is the contract. The library exists so that tests
//! can run the whole daemon on a platform that changes nothing.

mod daemon;
mod leases;
mod network;
mod picker;
mod secrets;
mod server;
mod start;
mod state_dir;
mod store;
mod updates;
#[cfg(windows)]
pub mod windows;

pub use start::{Options, StartError, run};
pub use state_dir::{Access, StateDir};
pub use updates::{Installer, Ready, Updates};
