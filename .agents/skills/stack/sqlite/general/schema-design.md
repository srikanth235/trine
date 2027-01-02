# Schema and integrity

Start with `SCHEMA` in the [engine store](../../../../../crates/engine/src/store.rs) and the [serialized records](../../../../../crates/engine/src/record.rs). Trace a proposed field through writes, reads, history, deletion and recovery. Keep one source of truth for each fact. Decide whether a relationship owns its child before choosing a delete action.

- Consider [STRICT tables](https://www.sqlite.org/stricttables.html) and constraints to enforce the storage contract. SQLite can still coerce compatible values. Test stored types and boundary values through direct writes.
- A `CHECK` that evaluates to NULL passes. A `UNIQUE` index generally allows multiple NULLs. Use `NOT NULL` when absence is invalid and test the intended behavior for optional and composite keys.
- Reference primary or compatible unique parent keys. Match key order and collation. Index child keys when parent updates or deletes would scan growing tables. Verify [foreign key enforcement](https://www.sqlite.org/foreignkeys.html) on the actual connection. Changing it inside a transaction has no effect.
- Check remove, undo and erase with saved copies. Check every writer of constrained values. Keep hidden change data out of public projections.

Test creation and reopening. `CREATE TABLE IF NOT EXISTS` leaves an existing table unchanged. Verify how both schema and JSON record changes affect existing data. Follow the [change checks](../../../change/SKILL.md) for interruption and recovery.

[Sources, changes and licenses](../../SOURCES.md#sqlite)
