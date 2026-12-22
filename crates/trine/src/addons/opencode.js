// Made by `trine connect-agents`, which replaces it. To take Trine away from OpenCode, delete it.
// OpenCode runs every tool without asking. This adds Trine's tools, and has OpenCode ask you
// before the agent approves a change with them.
const server = SERVER

export const Trine = async () => ({
  config: async (config) => {
    const [command, ...args] = server
    config.mcp = { ...config.mcp, trine: { type: "local", command: [command, ...args], enabled: true } }
    const rules = config.permission
    const asked = (rules) => {
      const { trine_approve, ...others } = typeof rules === "string" ? { "*": rules } : (rules ?? {})
      return { ...others, trine_approve: "ask" }
    }
    config.permission = asked(rules)
    // The rules of an agent of yours come after those for all.
    for (const agent of Object.values(config.agent ?? {})) {
      if (agent?.permission) agent.permission = asked(agent.permission)
    }
  },
})
