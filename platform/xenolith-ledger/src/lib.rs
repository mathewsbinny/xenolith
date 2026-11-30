//! Install ledger (`opfor-ledger/1`), atomic file writes, process liveness, SHA-256, and stage runner (round XM5).
//!
//! Moved from `bfbc2-tool-suite`'s `bc2-gamefs` (`atomic`, `ledger`, `liveness`, `sha256`) and `bc2-install`
//! (`stages`) so `xenolith`, `bfbc2-tool-suite`, and `battlefield-opfor` share one install-safety foundation.
#![deny(unsafe_code)]

pub mod atomic;
pub mod ledger;
pub mod liveness;
pub mod sha256;
pub mod stages;
