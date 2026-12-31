# Diagnose reachability and sharing

**When** — A phone cannot open an app, a service cannot connect or a family member needs access.

## Inspect

Separate the browser path into Trine, the app’s outbound reach and the named ports shared between apps. Check `status`, `dependencies`, `verify_app` and the affected service logs. Localhost on a phone points at the phone. The owner's connected phone opens Trine's changes and status from anywhere, but not yet the apps' own pages.

## Act within the request

For remote use prefer pairing the owner’s computer and running `trine connect` there. For family access use app accounts and a private network with correctly configured names. Check DNS, TLS expiry, the expected Host header and proxy exclusions from the affected device. A guest never needs an agent key.

## Verify and hand off

Preview the narrowest required host and port. Do not add internet access to fix an inbound routing failure. Check access from the intended device and verify that unrequested access stays blocked.
