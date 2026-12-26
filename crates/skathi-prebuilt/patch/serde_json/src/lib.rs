//! `serde_json` 1.0.157 of the Skathi Rust kit. With it in `[patch.crates-io]` the types of other crates
//! (`serde_json::Value`, `uuid::Uuid`) implement the traits Skathi's native modules ask for.
#![no_std]

extern crate serde_json as kit;

pub use kit::*;
