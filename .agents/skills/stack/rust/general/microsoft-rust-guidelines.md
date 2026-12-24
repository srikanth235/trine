# Microsoft guidance for Rust libraries

Apply [Microsoft’s Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines/) to the interfaces shared across this workspace. Use the [repository’s Rust rules](../../rust.md) for thread safety, unsafe boundaries and compatibility.

| Review area | What to look for |
| --- | --- |
| Public surface | Keep one clear path to each operation. Use domain types where units or identity could be confused. Avoid exposing incidental dependency types through public signatures. |
| Errors and diagnostics | Give callers stable ways to distinguish expected failures without parsing strings. Keep underlying errors available when safe. Check `Debug`, `Display`, tracing and error sources for sensitive data, including nested types. |
| External effects | Keep the clock, entropy, files and network behind the existing owner. Test failure and recovery with deterministic inputs. Avoid hidden global state and work on startup. |
| Resource ownership | Make transfers and releases explicit. Provide a fallible completion path when the caller must observe a cleanup error. Keep destructors safe during unwinding. Review the [ownership and lifetime rules](general-practices.md#unsafe-and-ffi) for native handles. |
| Async work | Keep futures small and blocking work off the executor. Verify required thread bounds, cancellation and shutdown. Bound work by construction and measure bottlenecks before optimizing. |
| Verification | Exercise observable behavior across the relevant crate and feature boundaries. Use [Land](../../../land/SKILL.md) for the project's approved checks. |

[Sources, changes and licenses](../../SOURCES.md#rust)
