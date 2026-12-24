# Scripts and automation

Follow the declared interpreter. Quote paths, forward arguments separately and check failures in
pipelines. Keep POSIX entry points usable with `sh`. Check Bash hooks against the Bash shipped on Macs.
Read staged files from the Git index when validating a commit, since a contributor can stage part of a file.

For Python, use the [harness guidance](python/general/general-practices.md) and
[Google style digest](python/general/google-python-style-guide.md). Check
[interfaces](python/general/code-style.md), [errors and logging](python/general/error-handling.md)
and [dates and clocks](python/general/datetime.md) as needed.

Use argument lists for Python subprocesses. Give tests disposable directories and clean up only
processes and files they own. Keep tokens, passwords and trial transcripts out of build logs and commits.

In [GitHub Actions](security/general/getsentry/gha-security-review.md), pass PR text through environment variables and quote it as data. Use read permissions for
checks. Keep publishing steps restricted to the intended tag event. Exercise a rejected input as well
as a working one with the same script CI runs.
