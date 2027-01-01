# TypeScript and JavaScript by runtime

Start from the entry point and its caller. The [dashboard](../../../../../web/package.json) uses TypeScript and React in the browser. Node runs the build and browser harness. The [page for phones](../../../../../web/src/phone/main.tsx) is built apart from the dashboard and brings WebAssembly from Rust.

## TypeScript contracts

- Keep [strict checking](../../../../../web/tsconfig.json) enabled. Derive request and reply types from the generated union with `Extract` as in the [API client](../../../../../web/src/api.ts). Use [discriminated unions](https://www.typescriptlang.org/docs/handbook/2/narrowing.html#discriminated-unions) to make mutually exclusive states explicit.
- Treat external input as `unknown` until checked. A type assertion cannot validate JSON. Narrow by the reply tag and check required fields before using the value.
- Give a new state a visible outcome. For example, a `Record<Change["state"], ...>` like the [dashboard labels](../../../../../web/src/words.ts) makes a missing case a type error. Use an exhaustive `never` check for a switch over a closed union.
- Separate pure transformations from state and rendering. Import types with `import type`. Keep helpers close to their callers until multiple consumers need the same behaviour.

## Node build and smoke scripts

- Use native [ES modules](https://nodejs.org/docs/latest-v22.x/api/esm.html), explicit file extensions on relative imports and `node:` specifiers for built-ins. Resolve module-owned resources relative to `import.meta.url`. Preserve any documented working directory for command input.
- Await [filesystem operations](https://nodejs.org/docs/latest-v22.x/api/fs.html) in dependency order. Never issue overlapping writes to the same target. Restrict replacement to the intended generated directory and verify the assembled files, links and headers.
- For [child processes](https://nodejs.org/docs/latest-v22.x/api/child_process.html), pass an executable and separate arguments with shell expansion disabled. Handle both launch failure and nonzero exit. Propagate failure to the caller without printing credentials.

## Browser code

- Prefer native controls and event listeners. Keep keyboard access, focus, reduced motion and theme selection usable. Derive state from one owner and keep event handling separate from rendering.
- Validate data and allowed URL schemes before use. Render untrusted strings as React text children or use [textContent](https://developer.mozilla.org/en-US/docs/Web/API/Node/textContent) in a plain DOM text container. Keep untrusted values out of HTML markup.
- When using [Fetch](https://developer.mozilla.org/en-US/docs/Web/API/Fetch_API/Using_Fetch), check HTTP status and validate the response shape. Cancel obsolete requests or discard stale results before updating the view.
- Reproduce performance issues in the relevant runtime. Profile Node for build work or the browser for scripting, layout and paint. Compare the same input before and after and keep traces private.

[Sources, changes and licenses](../../SOURCES.md#typescript)
