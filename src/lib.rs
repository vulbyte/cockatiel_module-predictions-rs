//! Cockatiel predictions module — unified chat predictions.
//!
//! Pure, socket-free logic lives in [`logic`]: command parsing, wager
//! validation, parimutuel settlement, double-down chains, persistence JSON and
//! generic event rendering. The `predictions` binary is a thin async shell over
//! these functions.

pub mod logic;
