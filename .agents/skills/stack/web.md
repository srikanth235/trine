# Web and JavaScript

Use [TypeScript and JavaScript practices](typescript/general/general-practices.md) for the relevant
runtime. Start with the API contract for new dashboard states.

Generate `web/src/types.ts` with `(cd web && pnpm types)` from the [Rust API](../../../crates/core/src/api.rs).
Edit the source schema and leave the generated file untracked.

Use the [API client](../../../web/src/api.ts) for session handling and the
[shared state](../../../web/src/state.tsx) for updates. Keep the dashboard token scoped to its origin.
A cookie shared with app hosts could expose it to an app. Handle stale answers after navigation.
Use [Design](../design/SKILL.md) for owner-facing choices and [flows](../../../web/flows.mjs) for
browser assertions by role and accessible name.

The [agent add-ons](../../../crates/trine/src/addons) run in their clients. Check the client's actual
tool registration and approval prompt when changing one. Dashboard tests do not load these scripts.
