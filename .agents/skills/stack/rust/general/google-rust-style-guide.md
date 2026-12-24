# Google Rust style

Apply the [Google Rust Style Guide](https://google.github.io/styleguide/rustguide.html) for organization, naming and readability. Let the workspace formatter and Clippy configuration settle mechanical questions. Adapted under [CC BY 3.0](../../licenses/google-styleguide-LICENSE).

- Organize modules around a clear responsibility. Keep the exported path short and details private. Use explicit imports. Qualify function calls when the module tells the reader who owns the operation.
- Prefer a single owner and borrow at read-only boundaries. Use shared ownership when the lifetime genuinely spans multiple owners. Keep mutable access narrow.
- Give parameters and return types meaningful names. Replace ambiguous Boolean switches and tuples with enums or named fields. Use conventional getters and mutable accessors. Check [API conventions](rust-api-guidelines.md) for reusable interfaces.
- Prefer direct control flow and early returns when nested conditions obscure the successful path. Use pattern matching to cover domain alternatives and keep fallible operations visible.
- Preserve the caller’s ability to handle errors. Avoid exposing secrets in debug output, panic messages or error context. Follow [Trine’s style guide](../../../../../CONTRIBUTING.md#style) and [unsafe boundaries](general-practices.md#unsafe-and-ffi).

[Sources, changes and licenses](../../SOURCES.md#rust)
