# Rust safety review

Adapted from Trail of Bits’ Rust review and Rust Sharp Edges under [CC BY-SA 4.0](../../../licenses/trailofbits-skills-LICENSE).
[Sources and changes](../../../SOURCES.md#security).

Follow one value from the safe caller through the native operation and back. For example,
the [Linux host](../../../../../../crates/host/src/linux.rs) creates an inotify descriptor,
checks for an error, transfers ownership to `OwnedFd` and then installs the watch. If installing
the watch fails, the descriptor still has an owner that closes it.

| Boundary | What to establish |
| --- | --- |
| Native memory | The pointer stays valid and aligned for the entire borrow. Length and initialized bytes agree. An empty buffer follows the native API’s rules. |
| Arithmetic | Use checked arithmetic for byte counts and offsets. Check narrowing conversions and signed system call results before using them as sizes. Verify the same contract in debug and release builds. |
| Cleanup | Account for early returns, panic and cancellation. Keep memory safety independent of a destructor running. Keep unwinding within a compatible ABI. |
| Threads | Verify the underlying resource supports the claimed sharing. Document the lifetime of callbacks and avoid holding a guard across suspension. |
| Failure | Return a bounded error for malformed input. Check that errors and debug formatting cannot expose credentials or raw process state. |

Review the safe wrapper’s caller obligations alongside [Rust and FFI practices](../../../rust/general/general-practices.md#unsafe-and-ffi).
Exercise error returns with valid inputs to the native API.
