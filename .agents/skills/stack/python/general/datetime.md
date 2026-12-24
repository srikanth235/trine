# Python dates and time

Use [datetime](https://docs.python.org/3.11/library/datetime.html) to distinguish a civil date from an instant. A day-only field stays a `date`. Represent instants with aware datetimes, normalize to UTC for comparisons and preserve the contract’s precision at serialization.

- Require an explicit source zone or offset. `astimezone` converts an instant. `replace(tzinfo=...)` assigns an interpretation to the same clock fields.
- Use [zoneinfo](https://docs.python.org/3.11/library/zoneinfo.html) for named zones. Convert to the destination zone before selecting a calendar day. Cover ambiguous and missing local times around daylight saving transitions and test midnight boundaries.
- Inject the clock for deterministic tests. Measure durations with a monotonic clock. Keep wall time out of reproducible outputs.

Adapted from [Owen Lamont's python skills](https://github.com/owenlamont/skills/blob/28e65a0ad298a69078d32460feb849209e1f95d8/skills/python-datetime/SKILL.md) (MIT, [license](../../licenses/owenlamont-skills-LICENSE)).

[Sources, changes and licenses](../../SOURCES.md#python)
