import { defineConfig } from "vite";
export default defineConfig({
  // Small files stay files, because the dashboard's rules don't allow data: addresses.
  build: { assetsInlineLimit: 0 },
  // With `trine dev` running, `pnpm vite` shows edits at once.
  server: { proxy: { "/api": { target: "http://localhost:7474", changeOrigin: true, headers: { Origin: "http://localhost:7474" } } } },
});
