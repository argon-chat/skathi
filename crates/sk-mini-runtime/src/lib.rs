//! Values and collection for Skathi native programs.
#![cfg(feature = "mini")]

pub mod aot;
mod engine;
pub use engine::Vm;
