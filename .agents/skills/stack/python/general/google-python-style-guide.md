# Google Python Style Guide

This digest adapts the [Google Python Style Guide](https://google.github.io/styleguide/pyguide.html)
under [CC BY 3.0](../../licenses/google-styleguide-LICENSE). Use it with the
[Trine script conventions](../../scripts.md) and the interpreter that will run the script.

## Language rules

### Imports and packages

- Import modules with an explicit path so a caller can see which module owns a name.
  Use `from package import module` for a long path and aliases for established abbreviations or collisions.
  Individual names from `typing` and `collections.abc` are conventional exceptions.
- Avoid relying on the caller's working directory. Test the actual entry point. A script copied into a
  guest may have different sibling modules and a different interpreter than the developer's checkout.
- After the module docstring, group future imports, standard library, third-party and project imports
  in that order. Sort each group by full module name.

### Exceptions

- Raise a specific built-in exception such as `ValueError` for bad input. Use a project-specific
  `...Error` when callers need to distinguish the failure. Validate inputs explicitly because
  optimized Python can remove assertions.
- Keep `try` blocks short and catch only exceptions you can handle. Reserve a broad catch for an
  isolation boundary, a re-raise or a top-level handler that records failure and exits.
- Use a context manager or `finally` for cleanup. Chain exceptions with `raise ... from ...`
  after checking that the cause can be exposed safely.

### State and functions

- Keep mutable state local. Make module-level constants explicit. Keep any necessary caches private
  and document their lifetime. Avoid import-time work such as spawning a process.
- Defaults are evaluated once when the function is defined. For per-call lists or dictionaries,
  default to `None` and allocate inside the function.
- A nested function is useful for a small closure. Prefer a module-level function if it needs
  independent tests. Closures in a loop observe the final value of the captured variable unless
  bound explicitly with a default argument or `functools.partial`.
- Use one-line lambdas for simple expressions such as a sort key. Give a complex or reused
  transformation a name. Keep each function focused on one responsibility.
- Keep a conditional expression short enough to read on one line. Use ordinary branches for
  multiple actions or complicated alternatives.

### Iteration and generators

- Iterate over a file or container directly. Avoid mutating the container during iteration.
- Keep comprehensions to one loop and at most a simple filter. Prefer a generator when the result
  is consumed once. Use `try/finally` for resources held across yields and document `Yields`.
- Use `if seq` for nonempty sequences. Use `is None` for missing values when zero, an empty
  string or an empty collection is meaningful. Compare arrays explicitly where truth is ambiguous.

### Classes, decorators and threading

- Prefer plain attributes for simple values. A property can expose a cheap, unsurprising
  computation. Keep side effects and expensive work visible as method calls.
- Use `classmethod` for a named constructor or an operation on class state. Prefer module-level
  helpers when the function has no reason to belong to a class.
- Use `functools.wraps` to preserve metadata in decorators. Keep hidden work at import time to a
  minimum. Avoid metaclasses, reflection, dynamic inheritance and finalizers when ordinary functions
  and explicit resource ownership suffice.
- Use `queue.Queue` to communicate between threads. Protect shared state with a lock or condition.
  The behaviour of one built-in operation cannot guarantee an entire sequence is atomic.

## Style rules

### Layout

- Write one statement per line and indent with four spaces. Follow the surrounding file for line
  width. Google recommends 80 characters with exceptions for long paths, imports and literals.
- Break long expressions inside brackets. Align continued arguments or use a hanging indent.
  A trailing comma helps keep one item per line when the closing bracket stands alone.
- Separate top-level definitions by two blank lines and methods by one. Keep whitespace outside
  brackets. Use spaces around assignments and comparisons. Use `f(x=0)` for a keyword argument
  and `def f(x: int = 0)` for an annotated default.
- Give a directly executable script an interpreter line. Guard reusable modules with
  `if __name__ == "__main__":` and call `main()` there.

### Names, comments and docstrings

Use `snake_case` for functions, modules, parameters and variables, `CamelCase` for classes
and exceptions, and `UPPER_CASE` for constants. A leading underscore denotes an internal name.
Choose names that explain purpose and units. Keep short names local to small expressions.

Apply [Trine's style guidance](../../../../../CONTRIBUTING.md#style). When a docstring adds
necessary context, summarize what callers can rely on and use the relevant `Args`, `Returns`,
`Yields` and `Raises` sections. Avoid repeating the signature.

### Text, logging and resources

- Use consistent quoting. Prefer triple double quotes for docstrings and adjacent parenthesized
  literals for source wrapping. Collect fragments and use `"".join(parts)` in a loop.
- Pass a fixed logging format and separate safe arguments, as in `logger.info("Fetched %d rows", n)`.
  Identify the failing operation and field. Check tracebacks for [sensitive input](error-handling.md).
- Use `with` for files, sockets and locks. For an object with only `close()`, consider
  `contextlib.closing`. Verify whether a database context manager closes the connection or only
  finishes its transaction. Cleanup timing matters when a test restarts a server.

## Type annotations

- Annotate public interfaces and non-obvious values. Use abstract parameter types such as
  `Iterable[str]`, `Sequence[str]` or `Mapping[str, int]` according to what the caller must supply.
  Prefer concrete return types. Keep `Any` narrow and parameterize containers.
- Use explicit optional types for nullable values, such as `str | None` where supported.
  Distinguish text (`str`) from binary data (`bytes`). A fixed tuple can express a record shape,
  while a list represents a sequence of items of the same type.
- Give a complex reusable type a meaningful alias. Use type variables to express relationships
  across a signature. Use `Self` only on supported interpreters. Annotate empty containers when
  inference needs help, for example `items: list[int] = []`.
- Quote a forward reference or defer annotations where supported. Check runtime consumers before
  changing evaluation. Keep type-only imports inside `if TYPE_CHECKING:` when needed to avoid cycles.
- Resolve type errors at the source. Scope an unavoidable suppression to a specific line and
  error code with the reason. Type annotations alone cannot validate input from another process.

[Sources, changes and licenses](../../SOURCES.md#python)
