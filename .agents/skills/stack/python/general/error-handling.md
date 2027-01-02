# Python errors and logging

Use [Python exception chaining](https://docs.python.org/3.11/tutorial/errors.html#exception-chaining) to preserve a safe underlying cause when translating errors. Keep the protected block small, catch only failures the caller can handle and let unexpected errors reach the appropriate boundary. Use explicit checks for malformed input because optimization can remove assertions.

Report the failing operation, field name or row number when safe. Review the entire exception chain before exposing it. Tracebacks and subprocess errors can include input values, environment details, tokens or command arguments. Sanitize at the boundary. Never include credentials, owner content or agent transcripts.

Follow [logging guidance](https://docs.python.org/3.11/howto/logging.html) and Google style. Pass a fixed format string and safe arguments separately. Lazy formatting still exposes the values when logged. Report a failure once and return a failing status from the CLI.

Test malformed, missing and unexpected input. Assert both the failure and the absence of sensitive fixture values from output, including stderr.

Adapted from [Owen Lamont's python skills](https://github.com/owenlamont/skills/blob/28e65a0ad298a69078d32460feb849209e1f95d8/skills/python-error-handling/SKILL.md) (MIT, [license](../../licenses/owenlamont-skills-LICENSE)).

[Sources, changes and licenses](../../SOURCES.md#python)
