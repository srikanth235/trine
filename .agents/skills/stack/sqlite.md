# SQLite in the engine

Trine uses [bundled SQLite through rusqlite](../../../crates/engine/Cargo.toml). Read the
[store](../../../crates/engine/src/store.rs) and its caller together. Keep the working app, the
outcome of its change and any saved copy consistent across failures.

| Decision | Read | Check in Trine |
| --- | --- | --- |
| Add a field or relationship | [Schema and integrity](sqlite/general/schema-design.md) | Check serialized records, public output and access to hidden data after reopening. |
| Change an index or a history query | [Query plans](sqlite/general/query-performance.md) | Check the global and per-app views, including page boundaries. |
| Change write ordering or recovery | [Transactions and durability](sqlite/general/concurrency-durability.md) | Inspect `Store::finish`, then test interruption with the [crash harness](../../../crates/engine/src/tests/crash.rs). |
| Investigate a failure or a slow read | [Diagnostics](sqlite/general/diagnostics.md) | Use a disposable database and keep bound values out of logs. |
