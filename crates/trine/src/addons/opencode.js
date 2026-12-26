// Made by `trine connect-agents`, which replaces it. To take Trine away from OpenCode, delete it.
// OpenCode runs every tool without asking. This adds Trine's tools, and has OpenCode ask you
// before the agent approves a change with them.
const server = { type: "local", command: SERVER }
const approve = "trine_approve"

export default {
  id: "trine",
  // OpenCode 2.
  async setup(opencode) {
    await opencode.mcp.transform((servers) => servers.set("trine", server))
    await opencode.permission.hook("evaluate", (asked) => {
      if (asked.action === approve && asked.effect === "allow") asked.effect = "ask"
    })
  },
  // OpenCode 1.
  server: async () => ({
    config: async (config) => {
      config.mcp = { ...config.mcp, trine: { ...server, enabled: true } }
      const asks = (rules) => {
        const { [approve]: _, ...others } = typeof rules === "string" ? { "*": rules } : (rules ?? {})
        return { ...others, [approve]: "ask" }
      }
      config.permission = asks(config.permission)
      // The rules of an agent of yours come after those for all.
      for (const agent of Object.values(config.agent ?? {})) {
        if (agent?.permission) agent.permission = asks(agent.permission)
      }
    },
  }),
}
