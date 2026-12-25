# Monitor capacity and service quality

**When** — A health question, recurring slowness or low storage.

## Inspect

Use `monitoring`, `status`, `notifications` and `app`. Distinguish host disk, guest disk, memory pressure, a single service and a failing dependency. Use `before` with the oldest sample timestamp to read another page. Check observation times and gaps before inferring a trend. `live.disk_trend` and each app’s `disk_trend` extrapolate net growth over one to four hours. A missing estimate is inconclusive. Check `traffic` for request pressure.

## Act within the request

For a question, report findings without changing anything. Estimate time to exhaustion only from a sustained growth interval. Include headroom for local copies, archives and image downloads. Rule out a missing backup disk before treating an empty mount as free space.

## Verify and hand off

Give measured usage and the next decision point. Never prune backups to hide a capacity alert. Expanding the guest disk is irreversible and does not add host space. An offline host needs a separate external observer.
