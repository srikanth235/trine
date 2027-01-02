# Dependency review

Adapted from Trail of Bits’ Supply Chain Risk Auditor under [CC BY-SA 4.0](../../../licenses/trailofbits-skills-LICENSE).
[Sources and changes](../../../SOURCES.md#security).

Record the revision, manifest, resolved versions, ecosystems covered and omissions. The collector
described in Centraid’s reference does not read `Cargo.lock` or `pnpm-lock.yaml`. Both matter to Trine.

1. Compare the direct requirement to the resolved package and its transitive dependencies.
   Check the [Rust workspace](../../../../../../Cargo.toml), per-crate features and
   [web package](../../../../../../web/package.json). Separately account for external tools
   downloaded by [packaging](../../../../../../packaging/build.sh).
2. Identify which code runs during installation or compilation. Include build scripts, procedural
   macros and package lifecycle hooks. Check which job, credentials and artifacts they can access.
3. Match reported advisories to the resolved version. Record platform and feature conditions for
   exposure. Separate maintenance signals, such as an archived repository, from a confirmed defect.
4. Report what was examined, what had a finding and what could not be assessed. Missing publisher
   metadata leaves ownership unknown. A report covering zero resolved dependencies cannot establish
   that the dependency tree is clean.
