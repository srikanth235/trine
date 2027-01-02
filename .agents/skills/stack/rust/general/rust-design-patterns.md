# Rust design tradeoffs

Use [Rust Design Patterns](https://rust-unofficial.github.io/patterns/) and David Drysdale’s [Effective Rust](https://www.lurklurk.org/effective-rust/) to evaluate alternatives against actual callers.

| Problem | Approach |
| --- | --- |
| Two values share a representation but obey different rules | Use a newtype and validate at construction. Keep unchecked construction private. |
| A value changes state during an operation | Express valid transitions with enums or consuming methods. Use `take` or `replace` only when the intermediate state remains valid on early return or panic. |
| Cleanup must happen on every exit | Tie cleanup to an owned guard. Keep fallible commit or close explicit. Test the refusal path and early return. |
| Several implementations share behavior | Prefer a small trait at the boundary. Choose generics for static dispatch, a trait object for runtime variation or an enum for a closed set. |
| A borrow outlives its useful work | Narrow its scope, split disjoint fields or move the result to the caller. Introduce shared ownership only if the lifetime requires it. |

For persistent data or native handles, follow the existing [ownership and safety rules](general-practices.md). Verify that any refactor preserves observable behavior and avoids new work proportional to the full change history.

[Sources, changes and licenses](../../SOURCES.md#rust)
