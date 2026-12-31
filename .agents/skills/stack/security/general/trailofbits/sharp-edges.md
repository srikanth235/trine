# Designing for safe use

Adapted from Trail of Bits’ Sharp Edges configuration and language references under
[CC BY-SA 4.0](../../../licenses/trailofbits-skills-LICENSE). [Sources and changes](../../../SOURCES.md#security).

Check what a reasonable caller would do with partial information. Find the default in the code,
read its effect back to the owner and consider how a typo changes it.

- Distinguish missing, empty, zero and out-of-range inputs. Give each one a deliberate outcome.
  Use a named enum for choices like [where approval happens](../../../../../../crates/core/src/config.rs).
  Reject contradictory choices instead of silently picking one.
- Preserve the distinction between a missing settings file and a present file with invalid settings.
  Check which settings win across defaults, the file and command arguments.
- In Rust, distinguish identifiers and units in types. Propagate failed checks through `Result`.
  Keep defaults narrow even when a client omits a field.
- In TypeScript, validate a decoded object before narrowing its type. Use explicit comparisons when
  an empty string, zero or false carries meaning. Check that asynchronous responses still apply to
  the current view.
- In Python, avoid mutable default arguments, use explicit argument lists for subprocesses and
  catch only the expected exception. A failed check must stay visible to the caller.

For an approval change, test that an earlier preview cannot authorize a new consequence. Check the
[chat tests](../../../../../../crates/engine/src/tests/chat.rs) alongside the dashboard and the command.
