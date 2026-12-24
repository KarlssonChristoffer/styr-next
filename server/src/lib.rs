//! Styr's server: threads that outlive the window. `threads` runs them, `claude` speaks with Claude Code,
//! `store` keeps them on disk and `api` is the only way in.
pub mod api;
pub mod claude;
pub mod conversations;
pub mod copy;
#[cfg(windows)]
mod copy_job;
mod identity;
pub mod model;
mod ssh;
pub mod store;
pub mod terminal;
pub mod threads;
pub mod trust;
