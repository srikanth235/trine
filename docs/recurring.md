# Recurring maintenance

Trine can run a small set of owner-approved jobs while every AI client is offline.
The local engine starts each job, checks the result and records it for the next client.

## Choose a task

| Task | Scope | What the owner is approving |
| --- | --- | --- |
| `restart` | One running app | Interrupt service briefly and check that the app starts again. |
| `update` | One running catalog app | Install a newer patch on its current release line. The app may migrate data and restart. |
| `backup` | The entire server | Run the usual repository backup. It can stop each app briefly and apply the existing retention policy. |
| `drill` | One installed app | Read the newest repository copy into temporary storage, verify it and delete the test files. This tests stored bytes only. The live app stays in place. |

Recurring backups supplement the usual nightly schedule. Canceling a recurring plan leaves
the nightly schedule in place. A drill does not establish that an app can boot or that a
particular user can open their files. Continue to verify those tasks separately.

## Propose a plan

1. Read `maintenance` for the server clock, pending single windows and existing `plans`.
   Read `objectives` to check which repairs the owner permits. Verify the app's current
   revision, backup configuration and access limits. Confirm the owner's time zone.
2. Preview `recurring` with a task, the app when applicable and all five scheduling fields
   below. Use the same inputs in the proposal. Describe exactly what can stop, how frequently,
   and when the plan expires. The owner approves privately. Record the resulting change ID
   as the plan ID.
3. Check `maintenance` again. A successful proposal means the plan was saved. Only a
   later child change can confirm that work ran.

| Field | Meaning |
| --- | --- |
| `start` | First opening in Unix seconds. Its window may already be open. |
| `minutes` | Between 1 and 60 minutes during which Trine can start a job. Work can finish later. |
| `every_hours` | From 1 to 720 hours between openings. Intervals are fixed even when clocks change. |
| `until` | Expiry in Unix seconds, at most 366 days ahead. Only complete windows fitting before expiry qualify. |
| `max_runs` | From 1 to 366 windows. A missed window or a check finding no newer patch still uses one. |

For example, for a daily backup starting in ten minutes, use `task="backup"`, omit `app`,
set `start` to the reported `now` plus 600 seconds, `minutes=30`, `every_hours=24`,
`until` to that start plus 604,800 seconds and `max_runs=7`. Check the preview for collisions.
Trine accepts up to 32 active plans. Their windows must be separate from each other and from
pending one-time windows across all apps.

## Follow the outcome

`maintenance.plans` lists active plans and the 40 most recently created closed plans.
Each row includes the original schedule, the expected app revision and the current state.
For a waiting plan, check `next` and `end`. A running plan names its child in `change`.
`runs` contains the latest 12 outcomes in reverse order. Follow each child ID with `change`
for the work and any recovery steps.

- A busy app or a pending decision may delay starting. At most two retries are allowed,
  one minute apart, inside the same window. `retry_at` gives the next eligible time.
  Exhausting those attempts stops the plan. Trine never repeats a started child for that window.
- If the server was offline, a missed window is recorded. Trine does not run a backlog.
- Trine rechecks the actor, revision, permitted repairs and ordinary child policy. A revoked
  or changed device grant cancels its queued work. Changing the agent guard stops plans
  created by agents. Work already started can finish or recover safely.
- An update requires a unique catalog entry, an exact three-part version, the same registry,
  repository, major and minor release and a repository copy of the approved revision. Only
  the main image may change. Removing a digest pin, changing access or requiring another
  approval stops the plan. A successful patch advances the expected revision. An unrelated
  revision change requires a new plan.
- A failure, rollback, incomplete backup or failed storage check stops the plan. Read
  `reason` and the child change. Verify the app and its data before asking the owner to
  approve a replacement.

To end an active plan, propose `recurring` with `task="cancel"` and `plan` set to its ID.
Omit the app and scheduling fields. Verify that `maintenance` shows the cancellation.
