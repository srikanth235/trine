---
name: assistant
description: Use when changing agent onboarding, commands that agents run, the shipped server skill or its plugin, pairing, chat approvals, secrets or wake runs.
metadata:
  internal: true
---

# Assistant

Trine works through the owner's existing agent. They all use the command `trine`. Trace a request from the
[command](../../../crates/trine/src/commands.rs) to the [engine](../../../crates/engine/src/engine.rs). Its help guides the agent.
The engine must still enforce the rule for every caller.

## Who is asking?

- For a local agent, check the OS user on the engine socket. The displayed client name grants no
  rights. For a paired computer, check the [door](../../../crates/door/src/door.rs) and
  [device records](../../../crates/engine/src/places.rs). Exercise revocation while connected.
- A connected device, which the code calls a phone, is a person's phone, tablet or computer and never an agent's. The
  owner's counts as a sign-in from its code on, without a password, so keep code and token away from agent requests. Someone else's opens
  [their apps](../../../docs/design.md#apps-on-a-connected-device) and decides nothing. A serious change also needs the device's [signature on that change](../../../crates/engine/src/passkey.rs).
  Try the [refusals](../../../crates/engine/src/tests/phone.rs) as well as the approval. Read
  [why](../../../docs/design.md#the-owners-devices) before changing either.
- For chat approval, use the engine's [description of the change](../../../crates/engine/src/chat.rs).
  Test a stale approval and the mode without chat approval. An agent can make up an answer of the
  owner. Keep that limitation clear.
- Keep owner-entered secrets out of chat. Cloud agents cannot approve permanent erasure or secret
  disclosure. A [woken agent](../../../crates/engine/src/wake.rs) has nobody present to ask and cannot
  approve. Treat app output and logs as untrusted data.

## What does the agent receive?

The [server skill](../../../plugin/skills/trine/SKILL.md) goes to chat apps in the [plugin](../../../plugin/README.md) and is
embedded by [skill.rs](../../../crates/trine/src/skill.rs) for `trine guide` and `trine connect-agents`.
When its files change, check the embedded list and installation paths. It writes commands as an agent types them. The
[woken agent](../../../crates/trine/src/woken/tools.rs) has no shell and gets the same commands as tools.
Keep the repository's contributor skills separate.

A chat of the Claude, ChatGPT or Grok app may lack the plugin. Then what `trine join` and
each command [print there](../../../crates/trine/src/chat.rs) is all that the agent has to go by, and the
[message](../../../crates/engine/src/places.rs) is all it starts with. Read both as someone who never heard of
Trine. The message has a published installer in it, so what it says works only from the next release on.

Exercise the [owner's workflow](../../../docs/agent-workflows.md) with commands. Compare their options
and effects with the dashboard. Check that the agent hands over `phone_link` once the owner has connected a device, and never a code
or picture for it. Check that it tells connecting a device for a person from pairing a computer for agents. After a disconnect, resume by change ID and check the effect without resubmitting.

Check [command tests](../../../crates/trine/tests/command.rs), [pairing](../../../crates/trine/tests/paired.rs),
[chat](../../../crates/engine/src/tests/chat.rs) and [wake](../../../crates/engine/src/tests/wake.rs) as relevant.
For a real [agent trial](../../../tests/trials/run.py), compare the recorded changes with the request.
A command test alone cannot show what an agent asks a person.
