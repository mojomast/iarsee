//! Headless policy experiments with opt-in native storage and ordering.
#![forbid(unsafe_code)]

#[cfg(not(target_family = "wasm"))]
pub mod active;
pub mod authority;
#[cfg(not(target_family = "wasm"))]
pub mod durable;
#[cfg(not(target_family = "wasm"))]
pub mod journal;
pub mod membership;
#[cfg(not(target_family = "wasm"))]
pub mod ordering;
#[cfg(not(target_family = "wasm"))]
pub mod provision;
#[cfg(not(target_family = "wasm"))]
pub mod recovery;
