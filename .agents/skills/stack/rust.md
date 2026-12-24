# Rust

Apply the [Rust practices](rust/general/general-practices.md) and [Google style guide](rust/general/google-rust-style-guide.md).
For shared interfaces, compare the [Rust API checklist](rust/general/rust-api-guidelines.md) and
[Microsoft guidelines](rust/general/microsoft-rust-guidelines.md) with actual callers. Use the
[design patterns](rust/general/rust-design-patterns.md) to weigh ownership and abstraction choices.

Use the workspace edition and shared dependencies. Check the [default members](../../../Cargo.toml)
before relying on a workspace build. The runner needs libkrun. The Linux guest uses a reduced set of
[core features](../../../crates/core/Cargo.toml), including on a Mac host.

Model states with the [shared types](../../../crates/core/src/api.rs). Return actionable errors for
malformed requests, unavailable programs and failed I/O. Check that replies, diagnostics and logs
keep secrets private. Keep slow host work outside database transactions and shared locks.

For embedded SQL, follow the [SQLite guide](sqlite.md). For unsafe code and native resources,
apply the [Rust safety review](security/general/trailofbits/rust-review.md).
