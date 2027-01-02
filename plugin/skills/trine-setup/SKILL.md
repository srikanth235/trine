---
name: trine-setup
description: Set up a home server with Trine for someone, before there is one, and take it away again. Use when they want to host apps themselves, such as their photos or budget, ask which computer they need, are installing Trine, want to try Trine out first, say "set up Trine on my AWS" or another cloud, or want to get rid of the server.
---

# Set up a home server

If they only want to see Trine first, follow [the guide for trying it](references/try.md) instead. It runs in your own session, if that is a computer in the cloud, or on theirs.

1. Ask what they want to run, where that data lives now, who needs access and what they cannot afford to lose. Then choose the place with them: a computer at home, or a server they rent.
2. **A server they rent,** at AWS, Google Cloud, Azure, Hetzner, DigitalOcean or any other provider: you set it up for them, as in [the cloud guide](references/cloud.md). Then go on at step 5.
3. **A computer at home:** confirm the intended machine with its owner. Do not repartition or reuse a disk containing the only copy. Check the supported platforms in the [installation instructions](https://github.com/srikanth235/trine#install). Verify virtualization, RAM, storage, power and a USB drive or another place for backups. Use an SSD on a Pi.
4. The owner does the installing there. Give them the instructions for their platform. Keep privileged installation, the one-time setup code, sign-in and the recovery password in their private session. Have them run `trine doctor` after installation.
5. Then they connect their phone, tablet or computer with the picture or the code that the installation ends with. In Trine there they choose Claude, ChatGPT or Grok, which opens the app with a message to send. An agent on the server itself is connected with `trine connect-agents`, run as an ordinary user. Check with `trine status` that it is the right server, and that it doesn't say it is simulated.
6. Read the `trine` skill, then its guides `readiness` and `backups`. Install a small app first. Have the owner confirm the first sign-in from their device and verify an independent backup before onboarding irreplaceable data.

If the host cannot provide isolation or the intended credentials are unavailable, stop at that prerequisite. Do not offer an unrestricted shell on the server to the agent.

## Take it away again

First save what they want to keep, as under "Give it back" in [the cloud guide](references/cloud.md#give-it-back). A rented server is then deleted as it says there. On a computer at home the owner [removes Trine](https://github.com/srikanth235/trine#remove) with one line. That keeps the apps' data unless they ask to delete it too. On their devices they choose Forget this server.
