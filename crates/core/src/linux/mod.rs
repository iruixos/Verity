//! Package detection is read-only. The Gear Lever handoff is the only
//! manager-assisted write path and requires a reviewed transaction.
mod activity;
pub(crate) use activity::Activity;
mod discovery;
pub(crate) mod gear;
mod host;
mod launch;
mod updater;
pub use discovery::*;
pub use host::*;
pub(crate) use launch::mounted_program;
pub use launch::*;
pub use updater::check_updater;
pub(crate) use updater::{check_current, check_plan};
