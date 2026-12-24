# Python scripts and test harnesses

Start with the [Python guide](../../scripts.md). Separate parsing, scoring and transformation from I/O. Pass clocks, seeds and data sources in explicitly. Keep stable output order. For [agent trials](../../../../../tests/trials/run.py), compare the change record against the job independently of the agent’s own report.

## Files and processes

- Resolve repository resources relative to their owner. Respect the caller’s base directory for user-supplied paths. Use context managers, explicit UTF-8 for text and temporary directories for scratch files.
- Stream large inputs. Write a complete replacement in the destination directory before publishing it with `os.replace`. Validate inputs and output destinations before overwriting anything.
- Follow [subprocess guidance](https://docs.python.org/3.11/library/subprocess.html#security-considerations). Pass an argument list, check exit status, bound runtime when appropriate and keep untrusted data out of shell commands. Treat captured output and exceptions as sensitive.

## Reproducible tests

For [unit tests](https://docs.python.org/3/library/unittest.html), exercise empty, malformed and boundary inputs with temporary fixtures. Keep these tests independent of live accounts and wall time. For integration checks, name the machine, binaries and external services required.

| Symptom | First check |
| --- | --- |
| A sibling import fails in isolated mode | Check the entry point and explicit import paths. `-I` excludes the working and script directories from the default search path. |
| A subprocess times out | Check readiness, drained output pipes and child exit status. Clean up the child process on every exit path. |
| A trial runs the wrong job | Check the selected names against `python3 tests/trials/run.py --list`. |
| A catalog check loses data | Compare the [seed and verification steps](../../../../../apps/checks) and the manifest’s persistent paths across a restart. |

For a measured slowdown, reproduce the same input and seed, profile CPU with `cProfile` or allocations with `tracemalloc`, then repeat on the same interpreter. Keep traces private and separate timing reports from deterministic tests.

[Sources, changes and licenses](../../SOURCES.md#python)
