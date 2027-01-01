//! Core of GitMulti: safe pushes, backups and synchronisation on top of the system's Git.
//!
//! The core never prints and never asks. Operations that need a decision return
//! `confirmation_required` together with the plan.

pub mod accounts;
pub mod agent;
pub mod archive;
pub mod backup;
pub mod bundle_remote;
pub mod config;
pub mod cooldown;
pub mod copies;
pub mod ctx;
pub mod doctor;
pub mod error;
pub mod exec;
pub mod fsutil;
pub mod git;
pub mod http;
pub mod journal;
pub mod known;
pub mod lfs;
pub mod paths;
pub mod policy;
pub mod provider;
pub mod push;
pub mod rebuild;
pub mod redact;
pub mod relay;
pub mod remote_url;
pub mod restore;
pub mod retired;
pub mod scan;
pub mod sealed;
pub mod secretstore;
pub mod session;
pub mod setup;
pub mod stage;
pub mod sync;
pub mod targets;
pub mod transfer;
pub mod unpack;
pub mod verify;
pub mod watch;

pub use ctx::Ctx;
pub use error::{ErrorCode, GmError, Result};
