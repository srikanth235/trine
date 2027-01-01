# Deploy an isolated app

**When** — An owner asks for an app, a stack or a Compose conversion.

## Inspect

Check `readiness`. For a project link or an app outside the catalog, read `projects`. If a catalog file and guide exist, check that the publisher and version match the request. Check CPU support, persistent folders, companion services, first-account ownership and where data will leave the VM. Read `app-files` before converting Compose.

## Act within the request

Use one manifest per app. Pin versions, keep companion services in the same VM where appropriate, declare their readiness and minimize reach. Never mount the host Docker socket or assume privileged devices exist. Preview the complete file. Explain new trust, downtime and storage before `apply`.

## Verify and hand off

Use `verify-app` and the app-specific first-use check. Check that a backup includes it and that the owner can open it where they want to. `networking` helps if not. Stop after rollback and report which version still serves.
