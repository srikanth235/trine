---
name: trine-setup
description: Prepare a personal server for Trine before MCP is available. Help the owner install, connect a client and establish a recovery path.
---

# Set up a personal server

1. Ask where the data lives now, who needs access and what they cannot afford to lose. Confirm the intended machine with its owner. Do not repartition or reuse a disk containing the only copy.
2. Check the supported platforms in the [installation instructions](https://github.com/srikanth235/trine#install). Verify virtualization, RAM, storage, power and a second backup destination. Use an SSD on a Pi. Confirm KVM is available on a rented Linux machine.
3. Give the owner the release instructions for their platform. Keep privileged installation, the one-time setup code, sign-in and the recovery password in their private session. Have them run `trine doctor` after installation.
4. Start with loopback access. The owner runs `trine connect-agents` as an ordinary user, or pairs their laptop from Agents. Start a fresh conversation and call Trine `status`. Match the host, the expected identity and the simulated flag.
5. Read `guide` with topic `index`, then `readiness` and `backups`. Install a small app first. Have the owner confirm first login from their device and verify an independent backup before onboarding irreplaceable data.

If the host cannot provide isolation or the intended credentials are unavailable, stop at that prerequisite. Do not offer an unrestricted shell to the agent.
