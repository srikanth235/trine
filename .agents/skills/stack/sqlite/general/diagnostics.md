# SQLite diagnostics

Investigate the first failing statement on a disposable fixture. Keep owner data, keys, bound arguments, database files and profiler exports out of diagnostics. Use the [SQLite result codes](https://www.sqlite.org/rescode.html) and the extended code when available.

| Symptom | First check |
| --- | --- |
| `SQLITE_BUSY` or `SQLITE_BUSY_SNAPSHOT` | Inspect writer ownership, open readers and transaction lifetime. A stale snapshot needs a fresh transaction. Increasing a timeout cannot refresh it. |
| `SQLITE_LOCKED` | Look for an active statement or conflicting operation on the same connection or shared cache. |
| Constraint failure | Identify the failing constraint and its writers. Check foreign keys, conflict policy and delete actions. Preserve the error when the operation is invalid. |
| Missing table or schema mismatch | Check the selected database, the [schema](schema-design.md) and the statement that ran on open. Compare a new database with an existing one. |
| Missing row or wrong type | Compare the projection with the Rust decoder. Use `OptionalExtension` only when absence is an expected outcome. Keep other failures visible. |
| Slow read | Inspect the [plan](query-performance.md) for scans, large ranges, repeated inner loops and sorting. Check the caller for a query per item. |
| WAL growth or slow writes | Check transaction duration, idle cursors, batching and checkpoint progress against the [durability policy](concurrency-durability.md). |

For measured performance work, reproduce the same action at realistic volume, collect the plan and work counts, make one change and repeat. Use optimized builds and multiple samples for any timing report. Keep test assertions deterministic.

[Sources, changes and licenses](../../SOURCES.md#sqlite)
