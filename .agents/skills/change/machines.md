# Crossing the machine boundary

- Start at the [Host trait](../../../crates/core/src/host.rs). Follow a new operation through the
  [real host](../../../crates/host/src/lib.rs), [simulator](../../../crates/engine/src/simulated.rs)
  and [crash tests](../../../crates/engine/src/tests/crash.rs). A simulated failure should leave the
  same observable state as the corresponding host failure.
- Keep platform details in the [Linux](../../../crates/host/src/linux.rs) and
  [Mac](../../../crates/host/src/mac.rs) implementations. Both start a [runner](../../../crates/runner/src/main.rs)
  with a Linux [guest](../../../crates/guest/src/main.rs). Check both ends of the
  [VM protocol](../../../crates/core/src/vm.rs) when changing what crosses it.
- Each app has its own VM. Services within it share loopback. Follow outbound access from the
  [manifest](../../../crates/core/src/manifest.rs) through policy to the
  [host proxy](../../../crates/host/src/outbound.rs). Keep the proxy responsible for identifying the
  app, resolving names and enforcing permitted destinations. Check an allowed connection and a refused one.
- Prove startup and isolation with the [VM and emulated host tests](../../../CONTRIBUTING.md#packages-and-real-machines).
  A simulated app can exercise the engine without exercising any guest, hypervisor or service manager.
