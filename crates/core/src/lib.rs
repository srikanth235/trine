//! The contracts every part of Trine shares.
#[cfg(feature = "manifest")]
pub mod api;
#[cfg(feature = "manifest")]
pub mod config;
#[cfg(feature = "manifest")]
pub mod host;
#[cfg(feature = "manifest")]
pub mod launchd;
#[cfg(feature = "manifest")]
pub mod manifest;
#[cfg(feature = "manifest")]
pub mod paths;
pub mod relay;
pub mod vm;
#[cfg(feature = "manifest")]
pub mod wake;
