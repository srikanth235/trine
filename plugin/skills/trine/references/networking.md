# Diagnose reachability and sharing

**When** — A phone cannot open an app, a service cannot connect or a family member needs access.

## Inspect

Separate the browser path into Trine, the app’s outbound reach and the named ports shared between apps. Check `status`, `dependencies`, `verify-app` and the affected service logs. Localhost on a phone points at the phone. A connected phone opens apps inside Trine's page from anywhere if `people` has `phones` true. Without that the owner's shows only changes and status. An app's own phone app can't use this way.

## Act within the request

For remote use prefer pairing the owner’s computer and running `trine connect` there. For family access connect their phones with the `connectivity` guide, or use a private network with correctly configured names. Check DNS, TLS expiry, the expected Host header and proxy exclusions from the affected device. A guest never needs an agent key.

## Verify and hand off

Preview the narrowest required host and port. Do not add internet access to fix an inbound routing failure. Check access from the intended device and verify that unrequested access stays blocked.
