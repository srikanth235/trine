# Rust design and implementation

Apply the [Rust guide](../../rust.md) for the workspace and its supported Rust version. Use rustfmt and Clippy through [Land](../../../land/SKILL.md). Prefer a narrow fix to a lint suppression. Keep any justified exception local and explain the invariant.

## Ownership and API design

- Model invalid states out of the API. Give identities and units distinct types, use enums for mutually exclusive states and keep constructors responsible for validation.
- Accept borrowed input when the callee only reads it. Return owned values when the result must outlive its source. Clone when there is a real second owner. Keep lifetimes and generic bounds as narrow as the operation allows.
- Keep implementation details private. Expose operations that preserve invariants. Derive standard traits when their semantics hold. Verify that equality, ordering and hashing agree. Review `Debug` output for sensitive data.
- Use `Option` for expected absence and `Result` for failure. Preserve typed causes that callers can act on. Add safe context at the application boundary. Avoid unchecked unwraps. If an assertion fails, its message should identify the violated invariant without exposing owner data.
- Follow [shared comment guidance](../../../../../CONTRIBUTING.md#style). Document non-obvious failure modes, ownership and safety obligations. Remove obsolete paths together with their callers.

## Concurrency

Use `Send` when ownership can cross threads and `Sync` when shared references can cross threads safely. Require these bounds only where the caller needs them. Keep database access serialized by the [engine store](../../../../../crates/engine/src/store.rs). Never assert thread safety to bypass a compiler error.

- Keep lock scopes small and synchronous guards out of suspension points. Check for cancellation after each suspension that could leave a partially completed operation. Define who commits, rolls back or cleans up.
- Keep blocking FFI and SQLite work off async workers. Starting blocking work can outlive cancellation of the waiting task. Bound concurrency and make shutdown and cancellation explicit.
- Synchronize tests on observable completion. Cover error and cancellation paths and verify that no work outlives its owner.

## Unsafe and FFI

Keep unsafe operations close to the system calls they wrap. Compare the [guest socket helpers](../../../../../crates/guest/src/sys.rs) with the [Linux host](../../../../../crates/host/src/linux.rs). Use the [Rust Reference](https://doc.rust-lang.org/reference/behavior-considered-undefined.html) and [Rustonomicon FFI guidance](https://doc.rust-lang.org/nomicon/ffi.html) for safety. Use the [VM protocol](../../../../../crates/core/src/vm.rs) for messages that cross the host and guest boundary.

- Distinguish caller obligations from the operations used to uphold them. For unsafe functions state the caller’s preconditions under `# Safety`. In [Rust 2024](https://doc.rust-lang.org/edition-guide/rust-2024/unsafe-op-in-unsafe-fn.html), wrap unsafe operations in explicit, minimal blocks even in an `unsafe fn`. Explain why each block or unsafe implementation is sound with `// SAFETY:`.
- Check pointer validity, length, alignment, initialization, lifetime and aliasing before constructing references or slices. Check the return value before taking ownership of a file descriptor. Release each allocation exactly once through its owning allocator. Prevent unwinding across the C boundary.
- Verify cancellation, concurrent calls, callback lifetime and shutdown against real ownership. Exercise malformed inputs that are valid to pass under the contract. Never invoke undefined behavior as a test.

## Diagnostics and measurement

| Symptom | First check |
| --- | --- |
| Moved or conflicting borrow | Shorten the borrow, split disjoint fields or transfer ownership at the last use. |
| Returned reference to a local | Return an owned value or borrow from the caller’s storage. |
| Future is not `Send` | Identify the value retained across suspension. End guards and borrows before awaiting. Verify the task’s actual thread requirements. |
| Ignored `Result` | Propagate or handle failure where recovery is possible. Make any deliberate best-effort behavior explicit. |
| Slow request path | Inspect allocations, blocking, repeated calls and the [SQL plan](../../sqlite/general/query-performance.md) as data volume grows. |

Profile optimized builds with the same input before and after. Count work in tests, including statements, VM steps and rows where applicable. Keep traces private. Keep features additive because Cargo can unify them across dependencies. Check relevant combinations with the workspace’s existing tooling.

[Sources, changes and licenses](../../SOURCES.md#rust)
