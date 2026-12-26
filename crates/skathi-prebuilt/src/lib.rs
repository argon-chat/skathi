//! The [`skathi`](https://docs.rs/skathi) crate, already compiled.
//!
//! ```toml
//! [dependencies]
//! skathi = { package = "skathi-prebuilt", version = "0.15", features = ["prod"] }
//! ```
//!
//! The API is the `skathi` crate's, with a fixed set of features. It needs the exact Rust version
//! the kit was compiled with, which the build names when it finds another.

extern crate skathi as kit;

pub use kit::*;
