//! The crew: takes the requests of the owner, has agents carry them out, and brings their work to main. It asks the
//! governor for turns like everybody else.
#![expect(dead_code, reason = "the parts are built side by side, and the loop that joins them comes last")]

pub mod accounts;
pub mod commands;
pub mod git;
pub mod jobs;
pub mod mcp;
mod places;
pub mod round;
pub mod says;
pub mod setup;
pub mod steps;
pub mod store;
pub mod unity;
pub mod web;
