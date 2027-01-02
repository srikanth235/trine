# Web and JavaScript

Use [TypeScript and JavaScript practices](typescript/general/general-practices.md) for the relevant
runtime. Start with the API contract for new dashboard states.

Generate `web/src/types.ts` with `(cd web && pnpm types)` from the [Rust API](../../../crates/core/src/api.rs).
Edit the source schema and leave the generated file untracked.

Use the [API client](../../../web/src/api.ts) for session handling and the
[shared state](../../../web/src/state.tsx) for updates. Keep the dashboard token scoped to its origin.
A cookie shared with app hosts could expose it to an app. Handle stale answers after navigation.
The page for connected devices shows apps on a second website for the same reason. Read
[why](../../../docs/design.md#apps-on-a-connected-device) before the two exchange anything new.
Use [Design](../design/SKILL.md) for owner-facing choices and [flows](../../../web/flows.mjs) for
browser assertions by role and accessible name.
