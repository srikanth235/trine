// Made by `trine connect-agents`, which replaces it. To take Trine away from Pi, delete it.
// Pi runs every tool without asking. This adds Trine's tools, and asks you before the agent
// approves a change with them.
const [command, ...args] = SERVER;

export default function (pi) {
  pi.registerMcpServer("trine", { command, args, exposure: "direct" });
  pi.on("tool_call", async (event, ctx) => {
    if (event.toolName !== "mcp__trine__approve") return;
    const allowed = ctx.hasUI && (await ctx.ui.confirm("Allow this on your Trine server?", String(event.input.allows)));
    if (!allowed) return { block: true, reason: "The owner didn't allow it. Leave it, unless they ask for something else." };
  });
}
