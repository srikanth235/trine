# Rust API review

Use the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/) to review the interface at its call sites. Include the error, cancellation and cleanup paths.

## Naming and ownership

- Use `as_` for cheap borrowed views, `to_` for conversions that can do work, and `into_` for conversions that consume the source. Keep iterator names consistent with what they yield and how they borrow.
- Prefer `From` for obvious, infallible conversions and `TryFrom` for validated or fallible ones. Use a named operation when conversion needs policy, context or a choice of representations.
- Keep fields private when construction or mutation must preserve an invariant. Provide `Default` only for a meaningful default. Use a builder when independent optional parameters obscure the call site.

## Contracts

- Implement common traits when their promises hold. Test equality, ordering and hashing together. Ensure formatting is safe for logs. Choose `Display` for an intentional textual representation and keep stable wire encoding explicit.
- Check `Send` and `Sync` separately. Assert required bounds at compile time where the caller relies on them. Preserve thread confinement where the underlying resource requires it.
- Use typed errors and preserve safe causes. Document safety obligations and non-obvious failure modes using the [repository comment rule](../../../../../CONTRIBUTING.md#style). Examples should show correct cleanup and error handling.
- Consider the effect of new trait bounds, feature combinations and changed enum variants on every caller. Update consumers together under the [current change policy](../../../change/SKILL.md).

[Sources, changes and licenses](../../SOURCES.md#rust)
