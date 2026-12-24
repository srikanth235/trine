# Schedule maintenance and handle unattended work

**When** — A recurring check, a maintenance window or a request to act while the owner is away.

## Inspect

Record the owner’s time zone and acceptable downtime. Convert to UTC before preview. Check `maintenance`, `notifications`, `update_plan` and `recovery`. Exclude stopped apps and work awaiting a decision.

## Act within the request

Choose a single start window of at most 24 hours. Use Unix seconds from the server clock for `start` and `end`. Completion may be later. Set `task` to `restart` with one app, `backup` for the whole box without an app, or `update` with the app and exact new main `image` for a reviewed patch. Cancel pending work with `task=cancel` and `window` set to the schedule change ID. Preview `schedule` with the exact app, requested work and window. Review scope and dependencies. Keep the engine responsible for timing and failure handling. Do not assume an offline agent or a closed chat will run a timer.

## Verify and hand off

Verify the resulting change ID, final health and remaining work. Use `notifications` for outstanding problems. An unread notification is not proof of delivery. On failure or missed window report it and stop.
