//! The [`skathi`](https://docs.rs/skathi) crate, already compiled.
//!
//! ```toml
//! [dependencies]
//! skathi = { package = "skathi-prebuilt", path = "skathi/crates/skathi-prebuilt", features = ["prod"] }
//! ```
//!
//! `SKATHI_RUST_KIT` names the kit's directory, made by `bun scripts/build-rust-kit.ts`.
//!
//! The API is the `skathi` crate's, with a fixed set of features. It needs the exact Rust version
//! the kit was compiled with, which the build names when it finds another.

extern crate skathi as kit;

pub use kit::*;
