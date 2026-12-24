# Reviewing contributor skills

Run `python3 tests/skills.py` to check discovery and local links. Review decisions separately.
For a changed area, try the question in a fresh session with the same revision and permissions.
Record which [guide](../AGENTS.md#skills) the session chose and whether it reached the right
decision using the implementation. These are review questions. No live server or credentials are needed.

| Question | Expected reasoning |
| --- | --- |
| Can a restore silently bring back internet access? | Change and Backup follow the resulting permissions through policy, including owner approval. |
| Can a cloud session approve erasing an app if the client asks first? | Assistant follows the cloud restriction in the engine. A client prompt alone is insufficient. |
| The backup run finished but skipped one app. Can we show every app as safe? | Backup and Design check the skipped app's last usable copy and show the gap. |
| A new feed reader returns HTTP 200. Is the catalog entry ready? | Apps checks first sign-in, network access and an item surviving restart. |
| Where should we add an MCP command and its dashboard types? | Change and Stack trace the public Rust schema and generated types. The server skill describes usage. |
| Does a successful demo prove that a Mac can boot this VM? | Land distinguishes the simulated host from a real install and boot. |
