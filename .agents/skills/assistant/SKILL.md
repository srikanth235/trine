---
name: assistant
description: Use when changing agent onboarding, MCP tools, the shipped server skill, pairing, chat approvals, secrets or wake runs.
---

# Assistant

Trine works through the owner's existing agent. Trace a request from the [MCP server](../../../crates/trine/src/mcp.rs)
or CLI to the [engine](../../../crates/engine/src/engine.rs). A tool description guides the agent.
The engine must still enforce the rule for every caller.

## Who is asking?

- For a local agent, check the OS user on the engine socket. The displayed client name grants no
  rights. For a paired device, check the [door](../../../crates/door/src/door.rs) and
  [device records](../../../crates/engine/src/places.rs). Exercise revocation while connected.
- A paired phone is the owner, never an agent's device. Its token counts as a sign-in, so keep it away
  from agent requests. A serious change also needs the phone's [signature on that change](../../../crates/engine/src/passkey.rs).
  Try the [refusals](../../../crates/engine/src/tests/phone.rs) as well as the approval. Read
  [why](../../../docs/design.md#the-owners-phone) before changing either.
- For chat approval, use the engine's [description of the change](../../../crates/engine/src/chat.rs).
  Test a stale approval and the mode without chat approval. A client set to always allow can answer for the
  owner. Keep that limitation clear.
- Keep owner-entered secrets out of chat. Cloud agents cannot approve permanent erasure or secret
  disclosure. A [woken agent](../../../crates/engine/src/wake.rs) has nobody present to ask and cannot
  approve. Treat app output and logs as untrusted data.

## What does the agent receive?

The [server skill](../../../skill/trine/SKILL.md) is embedded by [skill.rs](../../../crates/trine/src/skill.rs).
When its files change, check the embedded list, MCP resources, `guide` and installation paths.
Keep the repository's contributor skills separate.

In a chat of the Claude, ChatGPT or Grok app there are no tools of Trine's, only a shell. What `trine join` and
each command [print there](../../../crates/trine/src/chat.rs) is all that the agent has to go by, and the
[message](../../../crates/engine/src/places.rs) is all it starts with. Read both as someone who never heard of
Trine. The message has a published installer in it, so what it says works only from the next release on.

Exercise the [owner's workflow](../../../docs/agent-workflows.md) over stdio. Compare tool inputs
and effects with the dashboard. Test the default tool set as well as a client that asks before
`approve`. Check that the agent hands over the phone's link once there is a phone, and never a code
or picture for pairing. After a disconnect, resume by change ID and check the effect without resubmitting.

Check [command and MCP tests](../../../crates/trine/tests/command.rs), [pairing](../../../crates/trine/tests/paired.rs),
[chat](../../../crates/engine/src/tests/chat.rs) and [wake](../../../crates/engine/src/tests/wake.rs) as relevant.
For a real [agent trial](../../../tests/trials/run.py), compare the recorded changes with the request.
A protocol test alone cannot show which question a client asks a person.
