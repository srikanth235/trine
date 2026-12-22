//! The contracts every part of Trine shares. Nothing here does any I/O.
#[cfg(feature = "manifest")]
pub mod api;
#[cfg(feature = "manifest")]
pub mod manifest;
pub mod vm;
