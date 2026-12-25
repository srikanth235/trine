# Deploy an isolated app

**When** — An owner asks for an app, a stack or a Compose conversion.

## Inspect

Check `readiness`. For a project link or an app outside the catalog, read `projects`. If a catalog file and guide exist, check that the publisher and version match the request. Check CPU support, persistent folders, companion services, first-account ownership and where data will leave the VM. Read `app_files` before converting Compose.

## Act within the request

Use one manifest per app. Pin versions, keep companion services in the same VM where appropriate, declare their readiness and minimize reach. Never mount the host Docker socket or assume privileged devices exist. Preview the complete file. Explain new trust, downtime and storage before `apply`.

## Verify and hand off

Use `verify_app` and the app-specific first-use check. Confirm a recovery copy and the owner’s actual access path. Stop after rollback and report which version still serves.
