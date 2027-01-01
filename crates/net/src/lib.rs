//! Everything in Heron that uses the network. The updater sends its own requests, with the rules in `updates`.

pub mod imap;
mod pictures;
pub mod setup;
pub mod signin;
pub mod updates;
mod web;

pub use pictures::{Batch, Picture, Pictures, Refused};
