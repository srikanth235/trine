---
name: product
description: Use when deciding Trine's scope, what an owner can delegate, what needs consent or what protection an app can promise.
metadata:
  internal: true
---

# Product

Trine makes the server side of self-hosting simple, for people and for their agents. Giving each app an address that
works at home is part of that. What connects to an app, such as Immich's phone app, isn't: Trine neither ships nor
configures it.

Start from the owner's task and the [limits Trine publishes](../../../README.md). An owner can ask
an existing agent to look after a server and leave. Routine health checks, restarts, rollback and
configured backups must keep working without a model, a signed-in agent or a chat window.

Write the [agent's workflow](../../../docs/agent-workflows.md) from a fresh conversation. The agent
must be able to discover the task, propose it and verify the result. The dashboard is optional for
routine work. Identify the exact point at which a person must decide or enter something privately.

Before changing a default, work through three questions.

1. **Who gets more access?** Describe the actual difference in network reach, secrets or control.
   Even a reversible edit can let data leave the machine. Check [engine policy](../change/SKILL.md)
   and [consent](../assistant/SKILL.md) before promising automatic execution.
2. **What survives failure?** Trace the app's data as well as its image. Explain what happens if the
   server restarts midway or the disk disappears. [Recovery](../backup/SKILL.md) depends on which copy
   exists and where it lives.
3. **What can the owner see and do next?** Show the actor, reason, effect and outcome. A person using
   the dashboard should be able to understand an agent's change after the conversation has ended.

Use the [access guide](../../../docs/access.md) when a feature changes who can reach the server.
Keep the assumptions about privileged users, agent auto-approval and browser content visible.
If a proposal changes one of these promises, spell out the tradeoff and update the affected guidance.
