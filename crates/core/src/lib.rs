//! The rules of Powercrew.
//!
//! Nothing in this crate reads a clock, a file or the system. Time and readings come in as arguments and
//! decisions go out as values, so every rule can be tested, simulated and replayed.

pub mod classify;
#[cfg(feature = "crew")]
pub mod crew;
pub mod governor;
pub mod kinds;
pub mod pressure;
pub mod proto;
pub mod shell;
pub mod units;

/// The product name, in one place.
pub const NAME: &str = "Powercrew";
/// The command name, in one place.
pub const COMMAND: &str = "powercrew";
/// The name macOS knows the background service by.
pub const SERVICE: &str = "io.github.carlosbrando.powercrew";
/// Where new versions come from.
pub const REPOSITORY: &str = "carlosbrando/powercrew";

/// Milliseconds of awake time since an arbitrary start. It stands still while the machine sleeps.
pub type Millis = u64;

pub const SECOND: Millis = 1_000;
pub const MINUTE: Millis = 60 * SECOND;
