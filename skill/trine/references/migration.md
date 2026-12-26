# Migrate data and switch over safely

**When** — Moving from another host, importing an existing installation or replacing a disk.

## Inspect

Inventory the source release, schema, media, accounts, integrations and writes in progress. Record counts without personal content. Read `dependencies`, `recovery` and `updates`. A Compose conversion moves no data.

## Act within the request

Use the source app’s supported export with the owner. Rehearse the import on a separate target with outbound jobs disabled. Read `guide` topic `operations`. For a Trine backup use `restore_isolated` on an empty target with private owner input. Never point a trial at the live database.

## Verify and hand off

Compare counts and a known sample. Agree on an outage, freeze writes, transfer the final delta and switch clients once. Keep the old system read-only during the fallback period. After writes on the target, reconcile them before any switch back.
