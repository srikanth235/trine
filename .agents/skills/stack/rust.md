# Rust and SQLite

Use the workspace edition and shared dependencies. Check the [default members](../../../Cargo.toml)
before relying on a workspace build. The runner needs libkrun. The Linux guest uses a reduced set of
[core features](../../../crates/core/Cargo.toml), including on a Mac host.

Model states with the [shared types](../../../crates/core/src/api.rs). Return actionable errors for
malformed requests, unavailable programs and failed I/O. Check that replies, diagnostics and logs
keep secrets private. Keep slow host work outside database transactions and shared locks.

In the [SQLite store](../../../crates/engine/src/store.rs), bind values and preserve the transaction
that records both the working app and the outcome of its change. Check what observers read after
a write and a reopen. Use the [crash harness](../../../crates/engine/src/tests/crash.rs) for operations
that can fail between a host effect and a database update.
