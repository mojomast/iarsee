//! Headless policy experiments. No transport, storage or desktop integration.
#![forbid(unsafe_code)]

#[cfg(not(target_family = "wasm"))]
pub mod active;
pub mod authority;
pub mod membership;
