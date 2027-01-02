---
name: land
description: Use to choose verification, interpret CI, check a release, commit changes or update a Trine pull request.
metadata:
  internal: true
---

# Land

Choose a test that can catch the failure the owner would notice. Include refusal or recovery
when changing permissions or durable data. See [setup and platform exceptions](../../../CONTRIBUTING.md)
and the [CI jobs](../../../.github/workflows/check.yml) for prerequisites.

| Area | Evidence |
| --- | --- |
| Rust | `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo test --locked`. On macOS follow CI's package exclusions. |
| Commands or pairing | Run the affected `cargo test -p trine --test command`, `--test story` or `--test paired` suite. Distinguish a command check from a real agent trial. |
| Agent workflows | After building Trine and the dashboard, run `python3 tests/trials/journeys.py -v` with restic on PATH. Use [agent trials](../../../CONTRIBUTING.md#agent-trials) for a model's own choices and iroh. Record which model it was and whether it was paired. |
| Plugin | `claude plugin validate plugin`, then `packaging/plugin.sh`. Unpack the zip and connect with the program in it. Say which chat app was tried, if any. |
| Dashboard or shared API | `cargo build --locked` then `(cd web && pnpm install --frozen-lockfile && pnpm test)` with Playwright and Chromium available. Check the affected flow. |
| Page for connected devices, or apps in it | `(cd web && pnpm test:phone)` with the [tools that CI installs](../../../.github/workflows/check.yml) and the relay example built. It has a pretend fingerprint sensor, so say which real phone, tablet or computer was tried, if any. |
| Address or place for backups | `cargo test --locked -p trine-engine settings` and `-p trine-web home`, which has stand-ins for DuckDNS and Let's Encrypt. Say whether a real name, router or drive was tried. |
| Catalog, host or VM | Select the matching [catalog check](../apps/SKILL.md) or [machine test](../../../CONTRIBUTING.md#packages-and-real-machines). Record the platform and what actually booted. |
| Contributor guidance and hooks | Run `python3 tests/skills.py`, review the [decision cases](../../../tests/skills.md) and run `tests/hooks.sh` for the hooks. |

Review the staged diff and use the [commit convention](../../../CONTRIBUTING.md#commits-and-pull-requests)
for both the commit and PR title. Preserve unrelated work. Report what changed for users, checks run,
failures and missing evidence for the revision under review.

The [release workflow](../../../.github/workflows/release.yml) builds packages for certain PRs and
publishes on version tags. Distinguish compilation, a working install and a published release.
