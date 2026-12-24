//! Styr's server: threads that outlive the window. `threads` runs them, `claude` speaks with Claude Code,
//! `store` keeps them on disk and `api` is the only way in.
pub mod api;
mod changes;
pub mod claude;
pub mod conversations;
pub mod copy;
#[cfg(windows)]
mod copy_job;
pub mod dictation;
mod identity;
mod look;
pub mod model;
pub mod private;
mod repository;
mod sha256;
mod snapshot;
mod ssh;
pub mod store;
pub mod terminal;
pub mod threads;
pub mod trust;
