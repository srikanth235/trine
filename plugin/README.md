# Trine's plugin

It teaches Claude, ChatGPT and Grok to look after your [home server](https://github.com/srikanth235/trine).
Each chat still needs the message that you copy in Trine under Agents. The plugin alone lets nobody in.

## Add it once

The setting lets the chat reach your server. You find everything on the website of the app. After that it works
on your phone too.

| App | Setting | Plugin |
| --- | --- | --- |
| Claude | Settings, Capabilities: "Allow network egress", "All domains" | Plugins, Add, Add marketplace: `srikanth235/trine` |
| ChatGPT | Settings, Data controls, Work network access: "Allow public internet access" | Plugins, Skills, Create: upload [trine-skill.zip](https://github.com/srikanth235/trine/releases/latest/download/trine-skill.zip) |
| Grok | None | Skills, Import: [trine-skill.zip](https://github.com/srikanth235/trine/releases/latest/download/trine-skill.zip) |

In Claude Code: `/plugin install trine --marketplace srikanth235/trine`. Claude also takes a file: Plugins, Add, Upload plugin, with
[trine-plugin.zip](https://github.com/srikanth235/trine/releases/latest/download/trine-plugin.zip).
The files bring the `trine` program along. Without them a chat downloads it when it connects.

## What it may do

It has instructions and one program, and starts nothing by itself. The program can do what your server lets a chat
do. Your server asks you before anything serious, and never through the chat what only you may decide. You end the
access of a chat in Trine under Agents.
