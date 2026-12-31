# Resume work across agents and sessions

**When** — A timeout, two clients acting at once, a new session or an undo request.

## Inspect

Read `status.waiting`, `changes` and the relevant `change` IDs. Confirm the app, actor, previous version, exact request and impact. Ask which work to undo if the actor or scope is ambiguous.

## Act within the request

Read the current revision before editing. Give a write `--expected-revision` and a stable `--request-id`. For a lost reply retry the identical request with the same ID. For a conflicting revision read the new app file, compare and preview a new plan. Never reuse the ID for a different intent.

## Verify and hand off

Use `wait` for the original change. A rejected proposal ends that request. Hand off the change ID, verified state, outstanding approvals and recovery point. A prior agent’s closing words are evidence to check.
