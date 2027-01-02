# Security references

Start with the change in Trine. Identify the caller, the resource at stake and which process can
change it. Check the denied case as well as the allowed one. See the [sources and licenses](../../SOURCES.md#security).

| Question | Reference | Trine example |
| --- | --- | --- |
| How do we check a native call or an asynchronous task? | [Trail of Bits Rust review](trailofbits/rust-review.md) | [Guest system calls](../../../../../crates/guest/src/sys.rs) |
| Can an innocent setting grant more access? | [Trail of Bits Sharp Edges](trailofbits/sharp-edges.md) | [Configuration](../../../../../crates/core/src/config.rs) |
| Which rules hold for all inputs? | [Trail of Bits property testing](trailofbits/property-based-testing.md) | [Policy tests](../../../../../crates/engine/src/tests/policy.rs) |
| What does a dependency report establish? | [Trail of Bits supply chain review](trailofbits/supply-chain-risk-auditor.md) | [Rust](../../../../../Cargo.lock) and [dashboard](../../../../../web/pnpm-lock.yaml) lockfiles |
| Which jobs can use a token or publish an artifact? | [Sentry GitHub Actions review](getsentry/gha-security-review.md) | [Workflow definitions](../../../../../.github/workflows) |
