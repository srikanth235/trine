# Python interfaces

Apply the [Google Python style guide](google-python-style-guide.md) with the [repository comment rule](../../../../../CONTRIBUTING.md#style). Use [PEP 8](https://peps.python.org/pep-0008/) for style questions it leaves open. Prefer names that reveal units and intent, explicit imports and small functions with clear inputs.

- Use [type hints](https://docs.python.org/3/library/typing.html) supported by the interpreter that runs the script. Annotate public boundaries and non-obvious values. Retain postponed annotations where needed. Use syntax supported by CI, including `TypeVar` for generics when needed.
- Accept the narrowest interface the operation needs. Specify whether a sequence must be reusable or can stream once. Give ambiguous options keyword names.
- Prefer simple, immutable records for related values. Allocate mutable defaults per call or instance. Validate external data before treating it as typed. Type hints, `TypedDict` and casts do not check input at runtime.
- Keep module imports free of work such as parsing arguments, starting jobs and opening sockets. Use an explicit entry point and keep transformations testable in isolation.

Adapted from [Owen Lamont's python skills](https://github.com/owenlamont/skills/blob/28e65a0ad298a69078d32460feb849209e1f95d8/skills/python-code-style/SKILL.md) (MIT, [license](../../licenses/owenlamont-skills-LICENSE)).

[Sources, changes and licenses](../../SOURCES.md#python)
