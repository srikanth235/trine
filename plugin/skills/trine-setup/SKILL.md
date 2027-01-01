---
name: trine-setup
description: Help someone set up their own home server with Trine, before there is one. Use when they want to host apps at home, such as their photos or budget, ask which computer they need, or are installing Trine.
---

# Set up a home server

The owner does the installing. You help them choose, and check each step with them.

1. Ask what they want to run, where that data lives now, who needs access and what they cannot afford to lose. Confirm the intended machine with its owner. Do not repartition or reuse a disk containing the only copy.
2. Check the supported platforms in the [installation instructions](https://github.com/srikanth235/trine#install). Verify virtualization, RAM, storage, power and a USB drive or another place for backups. Use an SSD on a Pi. Confirm KVM is available on a rented Linux machine.
3. Give the owner the instructions for their platform. Keep privileged installation, the one-time setup code, sign-in and the recovery password in their private session. Have them run `trine doctor` after installation.
4. Then they open Trine on that computer, choose Agents, copy the message there and paste it in a new chat. An agent on the server itself is connected with `trine connect-agents`, run as an ordinary user. Check with `trine status` that it is the right server, and that it doesn't say it is simulated.
5. Read the `trine` skill, then its guides `readiness` and `backups`. Install a small app first. Have the owner confirm the first sign-in from their device and verify an independent backup before onboarding irreplaceable data.

If the host cannot provide isolation or the intended credentials are unavailable, stop at that prerequisite. Do not offer an unrestricted shell on the server to the agent.
