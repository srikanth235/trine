# GitHub Actions review

Adapted from Sentry’s GitHub Actions Security Review, copyright 2025 Functional Software, Inc. dba Sentry,
under [Apache-2.0](../../../licenses/getsentry-skills-LICENSE). This version selects defensive practices
and substitutes Trine workflows. [Sources and changes](../../../SOURCES.md#security).

For each job, trace the event, checked-out revision, runner, permissions, credentials and outputs.
Include scripts and local actions invoked by a step. Check the effective permissions of the job
under each event, especially when one workflow serves both pull requests and releases.

## Keep event data separate from commands

The [Contributing workflow](../../../../../../.github/workflows/contributing.yml) passes the title as
an environment variable and quotes it as a single argument. The shell sees a fixed command.

```yaml
- name: Check PR title
  if: github.event_name == 'pull_request'
  env:
    TITLE: ${{ github.event.pull_request.title }}
  run: .githooks/commit-msg --title "$TITLE"
```

Keep the same separation when the value enters a script or an action. Check how that consumer uses it.
Treat messages, issue text and artifacts as untrusted input even if an automated reviewer reads them.

## Separate checks and publication

- Give ordinary checks read permissions and disable persisted checkout credentials where possible.
  Keep secrets scoped to the job and environment that need them. Avoid printing sensitive outputs.
- Run proposed code on isolated runners without publication credentials. Keep privileged jobs away
  from untrusted checkout contents, caches and executable artifacts.
- Check the identity of external actions and pin reviewed revisions. Verify the origin of downloaded
  tools and release inputs. A cache key alone cannot establish their integrity.
- For [packaging](../../../../../../.github/workflows/release.yml), trace the event conditions for
  building, creating a release and uploading assets separately. Verify that a pull request can exercise
  the build without publishing and that only the intended tag can authorize publication.
