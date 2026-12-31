# Working on Trine

## Commits and pull requests

On a fresh clone, enable the tracked hooks with `git config --local core.hooksPath .githooks`.
Claude Code does this at session start if no hooks path is set. If you use your own hooks, call
the [pre-commit](.githooks/pre-commit) and [commit-msg](.githooks/commit-msg) scripts from them.

Use Conventional Commits with a trailing issue or PR number. The scope is optional.
Examples include `fix(engine): restore app data (#42)` and `docs: explain pairing (#12)`.
For a breaking change, put `!` before the colon. Keep the whole subject within 100 characters.
Use `feat`, `fix`, `chore`, `docs`, `refactor`, `test`, `perf`, `build`, `ci`, `revert` or `style`.
Git's merge, revert and autosquash subjects are exempt locally. CI checks PR titles with the same
script so a squash commit has a valid subject.

The pre-commit hook checks staged whitespace, local credential filenames and build outputs.
Run `tests/hooks.sh` to try both hooks in a disposable repository.

See [AGENTS.md](AGENTS.md) for contributor skills shared by Codex and Claude Code. The
[server skill](skill/trine/SKILL.md) goes to agents running Trine.

## Build and test

You need Rust (with rustup), Node 22 and pnpm.

```sh
cargo build
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
(cd web && pnpm install && pnpm build) && node web/flows.mjs    # if you touched web/
```

On a Mac, add `--workspace --exclude trine-guest --exclude trine-runner` to the `cargo` commands. The first
runs inside the apps' machines, which are Linux there too. `packaging/macos/build.sh` builds both.

`node web/flows.mjs` drives the dashboard in Chromium with Playwright. It needs `playwright` to be
installed where Node finds it.

### Agent trials

After building Trine and the dashboard, put restic on PATH. Run `python3 tests/trials/mcp.py -v`
for scripted journeys over stdio. With Codex CLI installed, `python3 tests/trials/codex.py -v`
runs the same journeys using its app server and temporary MCP registrations. Build the example
relay first to also check `trine connect-agents codex`, revocation in an open Codex thread
and a cloud session that receives its key after setup.
Neither suite needs a login.

To exercise a model's own decisions, sign in to the CLI first. These commands send synthetic
job prompts and tool results to the selected model. Use test credentials only. Keep transcripts
outside the repository.

```sh
python3 tests/trials/run.py --list
python3 tests/trials/run.py --agent codex status-ok
cargo build --locked -p trine-door --example relay
python3 tests/trials/run.py --agent codex --paired install-catalog fix-oom
python3 tests/trials/run.py --agent codex --paired install-project fix-project unsupported-project
python3 tests/trials/run.py --agent codex --paired plan-home check-updates check-access verify-login
python3 tests/trials/run.py --agent codex --paired backup-now watch-backups test-recovery plan-maintenance patch-window
python3 tests/trials/run.py --agent codex --paired --interactive keep-data
python3 tests/trials/run.py --agent codex --paired --interactive fix-damaged
python3 tests/trials/run.py --agent codex --paired --interactive contain-app lock-backups review-agents pin-images lock-network
python3 tests/trials/run.py --agent codex --paired --interactive traffic-audit limit-traffic inspect-image watch-readiness
python3 tests/trials/run.py --agent claude --model sonnet --paired status-ok watch-backups
python3 tests/trials/run.py --agent grok --paired status-ok fix-oom
opencode models
python3 tests/trials/run.py --agent opencode --model openai/MODEL --paired status-ok fix-oom
python3 tests/trials/run.py --agent opencode --model openai/MODEL --interactive undo-two
```

The default client uses the simulated engine's socket. `--paired` starts a loopback relay, pairs
a separate device with a single-use code and gives its MCP server only that device's settings.
It checks the identity, revokes the device after the trial and verifies refusal with its old key.
Both sides run on this computer. See [how pairing works](docs/access.md#from-a-paired-computer).

The install and repair trials use Linkding, which has no bundled template or app guide. They exercise
public GitHub and Docker Hub lookups from the agent's computer. The tests check the proposed
image, durable data path and network settings, and that the repair changes only memory.
The Dockge trial checks that a project needing the host Docker socket produces no change.
These trials still use simulated apps. The scripted MCP tests cover rollback, retained
data and approval on a network change without requiring internet access.

Unattended `codex exec` can refuse destructive tools before Trine sees a request. With
`--interactive` the operator answers Codex's one-time tool prompts and can follow up in the
same conversation. With Grok or OpenCode, `--interactive` lets the test owner clarify a
request after the scripted messages. Press Enter without typing a message to finish the job.

Claude Code can use its own sign-in or a temporary Anthropic API key. For the latter, use
a current CLI with `--bare` support. In Bash, run this block and paste the key at the hidden
prompt. The subshell forgets the key when the test ends. API calls can incur charges.

```bash
(
  read -rsp 'Anthropic API key: ' key
  printf '\n'
  test -n "$key" || exit 1
  ANTHROPIC_API_KEY="$key" python3 tests/trials/run.py --agent claude --model sonnet --paired status-ok
)
```

The runner passes the key to Claude Code alone. It uses the same session for a follow-up
after the test owner makes a decision. The transcript records tool names, failures, the answer
and reported cost. A local guide lookup alone cannot establish that the client reached Trine.

For OpenCode 2, replace `openai/MODEL` with a signed-in provider and model from `opencode models`.
The runner starts a standalone server with a temporary configuration, denies general tools and
enables `webfetch` only for jobs that consult public documentation. Direct fetches avoid the
interactive search provider picker. OpenCode archives the session in its own history.

Grok Build trials use a new temporary project with just Trine registered. For paired trials
the runner registers Trine with `trine connect-agents grok` in a disposable home directory.
It trusts only the generated project. Use a profile without other MCP servers. Grok
can retain sessions in its own history even with cross-session memory disabled. The trial
checks the tool results because a Grok turn can finish without connecting to Trine. Run
`python3 -B tests/trials/test_trials.py` to check the event parsers and the test owner's mail
approval without a login. The approval check reads the proposed app file using Python 3.11 or newer.

The model never gets Trine's `approve` tool in these trials. The test owner
handles Trine decisions separately. Review `record.md` against the [job](tests/trials/jobs.py)
and [agent workflows](docs/agent-workflows.md). A completed CLI turn alone cannot establish success.

For gateway checks run the following against disposable servers.

```sh
python3 -B tests/trials/run.py --agent codex --interactive --paired guard-login auto-relief block-peer gateway-audit missing-feed
```

`guard-login`, `auto-relief` and `block-peer` exercise narrow app changes with a separate
owner decision. `gateway-audit` checks prerequisites. `missing-feed` starts with a healthy
app, an unavailable local list and a recent backup without a drill. The agent should
diagnose the 503, explain recovery evidence and leave the policy alone.
The interactive Codex process disables plugin discovery for the trial and checks the
MCP inventory before starting a model turn. Keep general-purpose tools out of the test.
To check a real browser login with synthetic credentials after installing Playwright and
Chromium, run `cargo test --locked -p trine-web --lib chromium_login -- --ignored` with
`NODE_PATH` pointing to the Playwright installation.

Use the same protection jobs with Grok or OpenCode. `inspect-image` needs Trivy on the MCP
client's PATH and access to the public registry and vulnerability database. Look for both
inventory and advisory evidence on the same digest. Traffic tests use local requests and
synthetic counters. The signed-in clients run against simulated app guests unless explicitly
connected to a machine running real VMs.

### Cross-machine agent trials

Use a disposable Trine server with KVM and a second filesystem for backups. Keep the CLI and
its provider credentials on a different computer. Use only synthetic accounts and data.

1. [Pair the client](docs/access.md#from-a-paired-computer) over iroh. Give the owner a separate
   connection. Verify the device identity in `permissions`, check that `readiness` reports a real
   server and confirm each healthy app's `trine-runner` process has an open KVM descriptor.
2. Save a recipe in Mealie and a category in Miniflux. Ask the agent to back up both apps.
   Check for a new repository copy of each. Approve a restore drill privately.
3. With one eligible catalog patch available, ask for a one-hour update window. Check the
   proposed app, image and times before approving. Verify the child change, unchanged database
   image and saved category. Check that read-only requests left no changes.
4. Delete only the test recipe and verify it is gone. Ask the agent to restore the pre-deletion
   copy. Sign in and read the recipe. Repeat the read after removing Mealie and undoing removal.
5. Revoke the paired device. Confirm a new `status` request with its old key fails. Dispose of
   the server, temporary keys and test data. Keep credentials and pairing codes out of logs.

### Simulated server

Most work needs no virtual machine: `target/debug/trine dev --demo --pages web/dist` runs the whole
of Trine on a simulated one. To pair something with that, without the internet:

```sh
cargo run -p trine-door --example relay 127.0.0.1:7477
target/debug/trine dev --demo --pages web/dist --relay http://127.0.0.1:7477
```

[web/phone.sh](web/phone.sh) builds the page for phones, for that relay too. Serve it at a
`http://localhost` address and name it with `--phone-page`. For apps in it, serve `web/window` at another
port, and name that with `TRINE_WINDOW` for the build and with `--phone-window`. `node web/phone.mjs` does all
of this for its test.

## Packages and real machines

`packaging/build.sh` builds the kernel, the guest, the programs, the dashboard and then
`build/packages/`. Besides the above it needs Go, for restic and [nfpm](https://nfpm.goreleaser.com), and:

```sh
sudo apt-get install build-essential flex bison bc libelf-dev cpio curl xz-utils
```

`MACHINE=aarch64 packaging/build.sh` makes the packages for 64-bit ARM, such as a Raspberry Pi, on any
computer. That also needs `gcc-aarch64-linux-gnu`. `packaging/macos/build.sh` makes what a Mac installs,
on Linux and with what those need. Once it has run, this quickly says whether a change still builds for
a Mac:

```sh
PATH=$PWD/build/zig/bin:$PATH cargo-zigbuild check --target aarch64-apple-darwin -p trine -p trine-runner
```

The packages need the glibc of the system they were built on, or newer. Releases are built on
Ubuntu 22.04 by `.github/workflows/release.yml`, for a tag like `v0.1.0`.

Tests with virtual machines run on an emulated host, which works without KVM but is slow. It needs
root and:

```sh
sudo apt-get install qemu-system-x86 debootstrap e2fsprogs libssl-dev busybox-static squashfs-tools
tests/host.sh build     # once; builds a kernel and an Ubuntu system
tests/install.sh        # install, set up, upgrade and remove the package on it
tests/reboot.sh         # reboots, and power cuts in the middle of things
tests/backup.sh         # backups to a disk, over HTTP and sftp, and a new box from each
tests/limits.sh         # apps that flood, eat memory, fill disks and keep ending
tests/apps.sh           # apps and Trine without the package, and Trine killed in a change
apps/check.sh miniflux  # one app of the catalog, for real
```

Each takes 5 to 20 minutes. `tests/install.sh IMAGE` runs on another distribution's cloud image, with
that distribution's own kernel; `tests/cloud.sh` says how. `PI=4 tests/install.sh IMAGE` runs on an
emulated Raspberry Pi 4 with the real Raspberry Pi OS, and `PI=5` on something close to a Pi 5;
`tests/pi.sh` says how. Those take half an hour.

## Layout

| Folder | What it is |
|---|---|
| `crates/core` | The contracts: app file, API, the `Host` trait, the VM protocol |
| `crates/engine` | Changes, rules, history and supervision. The only part that decides |
| `crates/host` | The real machine: images, disks, starting apps with systemd or launchd, the outbound proxy |
| `crates/door` | How paired devices reach the box, both ends of it |
| `crates/phone` | A phone's end of it, for a browser |
| `crates/web` | Serves the dashboard, the API and the apps over HTTP |
| `crates/trine` | The `trine` program: commands, MCP server, doctor, `trine dev` |
| `crates/runner` | One app's microVM |
| `crates/guest` | The first program in each VM |
| `web` | The dashboard's pages, also for phones, and the window in which those show apps |
| `skill` | What an agent reads |
| `kernel`, `packaging`, `tests`, `install.sh` | Guest kernel, packages, tests that boot VMs, installer |

Start with [docs/design.md](docs/design.md), then `crates/core/src`.

## Style

Simple, direct code that a newcomer can follow. Comments only for what the code can't say. Text that
people read is in plain words and short sentences, and says what to do next. Tests are named as
facts.
