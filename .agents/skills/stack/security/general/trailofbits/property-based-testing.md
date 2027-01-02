# Choosing properties to test

Adapted from Trail of Bits’ Property-Based Testing under [CC BY-SA 4.0](../../../licenses/trailofbits-skills-LICENSE).
[Sources and changes](../../../SOURCES.md#security).

Choose a rule with an independent way to tell whether it held. Start with small, concrete examples
and include the failure that would matter to an owner.

| Property | Example |
| --- | --- |
| Round trip | Decode an encoded public reply and compare the fields that the protocol promises to preserve. |
| Invariant | Restoring an older record that grants new network access must still require the owner’s approval. |
| Reference result | Compare every page of change history with an independently sorted and filtered list, including duplicate times and a missing app. |
| Idempotence | Applying a normalization twice should give the same result as applying it once, when the contract promises canonical output. |

Generate inputs that satisfy preconditions directly. Excessive filtering can leave no interesting cases.
Keep a minimized failure as a regression example after confirming that the contract covers the input.
The following original references use Python and Hypothesis. The reasoning also applies to plain Rust
tests and requires no new dependency.

- [Generating inputs and selecting boundaries](property-based-testing/references/generating.md)
- [Reviewing assertions](property-based-testing/references/reviewing.md)
- [Interpreting a minimized failure](property-based-testing/references/interpreting-failures.md)
