# Transactions, durability and recovery

The [engine store](../../../../../crates/engine/src/store.rs) configures a single connection with WAL, full synchronization and secure deletion. Its update hook signals readers. A reader acquiring the same lock after a transaction must see one consistent outcome, including after rollback.

## Writes

- Keep one owner for a logical [transaction](https://www.sqlite.org/lang_transaction.html). Pass it to helpers. Commit related changes together and test rollback after a partial failure. Finish statements promptly. Keep network calls, expensive computation and suspension outside the transaction.
- Preserve the single writer. An immediate transaction can acquire the write lock early when the owner intends to write. Inspect contention and stale read snapshots before retrying. Only retry a whole operation when replay is safe.
- Prefer targeted updates. [REPLACE](https://www.sqlite.org/lang_conflict.html) can delete an existing row and trigger cascades. Use an explicit conflict target and update only the intended fields when an upsert is part of the contract. Verify dependents and history survive.

## Snapshots

Readers in [WAL mode](https://www.sqlite.org/wal.html) retain a snapshot. Long reads can block checkpoint progress. Release cursors and transactions promptly and keep cleanup incremental.

Committed data may still be in the WAL. For a consistent copy of a live database, use a [SQLite backup mechanism](https://sqlite.org/backup.html). Copying the main file alone can lose committed changes. Keep sidecars with the database. Trine’s [app backups](../../../backup/SKILL.md) cover a different set of data. Exercise engine restarts separately with the [crash harness](../../../../../crates/engine/src/tests/crash.rs).

[Sources, changes and licenses](../../SOURCES.md#sqlite)
