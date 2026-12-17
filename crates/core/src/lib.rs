//! Core library for SaveSync: links a game's save folder on Windows and Linux
//! to one shared folder on a drive both operating systems can read, and can
//! back that folder up to a private GitHub repository.
//!
//! Nothing in this crate prints or prompts. Every operation returns data, so
//! the GUI and the CLI can show it however they like.

pub mod config;
pub mod detect;
pub mod fsutil;
pub mod github;
pub mod gitsync;
pub mod health;
pub mod link;
pub mod platform;
pub mod scan;
pub mod secrets;
pub mod vdf;

pub use config::{GameEntry, Launcher, LocalSettings, Os, SharedConfig, SideEntry};
pub use link::{apply_link, plan_link, ConflictChoice, LinkPlan};
