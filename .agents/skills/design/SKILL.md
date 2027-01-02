---
name: design
description: Use for dashboard pages, interaction, accessibility, approval wording, CLI output and messages an owner sees.
metadata:
  internal: true
---

# Design

Answer the owner's immediate questions in plain language. Which app needs me? What will happen
to my data? How can I act or recover? Name the actor and put the consequence before technical detail.
Use [shared words](../../../web/src/words.ts) and [controls](../../../web/src/ui.tsx) across pages.

Start with what an agent receives in text and structured data. Check that a person can act on
its answer without knowing which page to open. Give a direct link for a private owner step, the one for
their connected devices first when there are any, and a change number the agent can follow after the owner returns.

- For a decision, show the engine's effects and reasons separately from the agent's explanation.
  Keep hidden characters visible in untrusted text. Follow the [change page](../../../web/src/pages/ChangePage.tsx)
  and [chat approval](../assistant/SKILL.md) for secrets and consent.
- Distinguish waiting, running, rejected, rolled back and failed. A rollback can leave the app working
  even though the requested update failed. A lost connection establishes neither outcome.
  Check [refresh and reconnect](../../../web/src/state.tsx) with two views of the same change.
- Explain the difference between removing an app and erasing its data. When an action can erase
  a backup as well, name that consequence before the owner chooses.
- Try the task by keyboard at wide and narrow widths. Label controls, keep focus usable after dialogs
  close and convey status in words as well as colour. Exercise the relevant
  [browser flow](../../../web/flows.mjs), including cancellation or failure.
