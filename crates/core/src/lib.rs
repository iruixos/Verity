//! Verity's non-graphical policy and Linux integrations.
#![forbid(unsafe_code)]

pub mod catalog;
pub mod controller;
pub mod coordination;
pub mod github;
pub mod install;
mod legacy;
pub mod linux;
pub mod plan;
pub mod releases;
pub mod state;
pub mod trust;
pub mod versions;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const ID: &str = "org.iruixos.verity";

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
