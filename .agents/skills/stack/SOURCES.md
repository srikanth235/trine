# Sources and licenses

Trine adapted these local references from [Centraid’s Stack skill at 12827fd](https://github.com/srikanth235/centraid/tree/12827fdbb628815faedff395b46ac5311c0d297c/.agents/skills/stack)
by Srikanth Srungarapu ([MIT](licenses/centraid-LICENSE)). The language guides keep the reviewed
practices with Trine paths, examples and platform assumptions. The upstream works retain their
own licenses. Use these documents as reading alongside the [local conventions](SKILL.md).

## Rust

- [BeautifulRust](https://github.com/morganlinton/BeautifulRust/blob/355776404b0a115df476401f86e3cbe2bc9cd15d/skills/rust-best-practices/SKILL.md) by Morgan Linton ([MIT](licenses/BeautifulRust-LICENSE)) and [Bama](https://github.com/daveebbelaar/bama/blob/22dc792ea040a35270c219c669f626594267aa1f/skills/code/performance/SKILL.md) by Dave Ebbelaar ([MIT](licenses/Bama-LICENSE)) inform [ownership and performance](rust/general/general-practices.md).
- [Google Rust Style Guide](https://github.com/google/styleguide/blob/c0dac57f2c52b7ddd228d5ffdf4040436f4d8880/rustguide.md) by Google ([CC BY 3.0](licenses/google-styleguide-LICENSE)), [condensed for this workspace](rust/general/google-rust-style-guide.md).
- The [API review](rust/general/rust-api-guidelines.md), [library guide](rust/general/microsoft-rust-guidelines.md) and [design tradeoffs](rust/general/rust-design-patterns.md) reference the [Rust API Guidelines](https://github.com/rust-lang/api-guidelines/blob/97a0969cb07fe4cabb0eed8a56234053f47d83dc/src/checklist.md), [Microsoft’s Pragmatic Rust Guidelines](https://github.com/microsoft/rust-guidelines/tree/28f83063c12243ff21247bf19f7d746328b5c293/), [Rust Design Patterns](https://rust-unofficial.github.io/patterns/) and David Drysdale’s [Effective Rust](https://www.lurklurk.org/effective-rust/).

## SQLite

[SQLite Operations](https://github.com/0xDarkMatter/claude-mods/blob/25a03abe26f6c595243a81104e831ab8c597bdbf/skills/sqlite-ops/SKILL.md)
by 0xDarkMatter ([MIT](licenses/claude-mods-LICENSE)) and [Bama](https://github.com/daveebbelaar/bama/tree/22dc792ea040a35270c219c669f626594267aa1f/)
([MIT](licenses/Bama-LICENSE)) inform the [storage guides](sqlite.md). The guides cite SQLite’s own
documentation for database behaviour.

## TypeScript

The [TypeScript and JavaScript guide](typescript/general/general-practices.md) adapts Centraid’s
`javascript/general/general-practices.md` and its JavaScript guide for Trine’s strict TypeScript,
React dashboard and Node 22. It draws on [TypeScript Best Practices](https://github.com/ofershap/typescript-best-practices/blob/2b0ac4025116f7677cda34bc03827505885c0268/skills/typescript-best-practices/SKILL.md)
by Ofer Shapira ([MIT](licenses/ofershap-typescript-best-practices-LICENSE)), [Anthony Fu’s skills](https://github.com/antfu/skills/blob/33347c73b1227a4e15ee653fc4d617ac2e820b86/skills/antfu/SKILL.md)
([MIT](licenses/antfu-skills-LICENSE)) and [Bama](https://github.com/daveebbelaar/bama/tree/22dc792ea040a35270c219c669f626594267aa1f/)
([MIT](licenses/Bama-LICENSE)).

## Python

- [Google Python Style Guide](https://github.com/google/styleguide/blob/c0dac57f2c52b7ddd228d5ffdf4040436f4d8880/pyguide.md) by Google ([CC BY 3.0](licenses/google-styleguide-LICENSE)), [condensed with local conventions](python/general/google-python-style-guide.md).
- [Owen Lamont’s skills](https://github.com/owenlamont/skills/tree/28e65a0ad298a69078d32460feb849209e1f95d8/skills) ([MIT](licenses/owenlamont-skills-LICENSE)) inform interfaces, dates and error handling. [Bama](https://github.com/daveebbelaar/bama/tree/22dc792ea040a35270c219c669f626594267aa1f/skills/code) ([MIT](licenses/Bama-LICENSE)) informs [diagnostics and profiling](python/general/general-practices.md).

## Security

The [local security index](security/general/INDEX.md) follows [Centraid’s selection and recorded revisions](https://github.com/srikanth235/centraid/blob/12827fdbb628815faedff395b46ac5311c0d297c/.agents/skills/stack/security/general/INDEX.md).
These are static references. The adaptations omit plugin instructions, executable collectors and attack walkthroughs.

- [Trail of Bits skills](https://github.com/trailofbits/skills/tree/c8b882174a4a) at `c8b882174a4a`. The documents under [trailofbits](security/general/trailofbits) remain under [CC BY-SA 4.0](licenses/trailofbits-skills-LICENSE). The review notes condense the originals with Trine examples. The three property testing reference files retain the Centraid copies unchanged.
- [Sentry skills](https://github.com/getsentry/skills/tree/c6bfe453920f) at `c6bfe453920f`, copyright 2025 Functional Software, Inc. dba Sentry ([Apache-2.0](licenses/getsentry-skills-LICENSE)). The [workflow notes](security/general/getsentry/gha-security-review.md) select prevention guidance and use Trine’s workflow as an example.

## Refreshing these references

Compare the pinned Centraid tree with the proposed revision, including its attribution and licenses.
Review changes to the applicable parts of each guide and preserve local decisions. Update this page,
retain notices and run `python3 tests/skills.py` from the repository root.
