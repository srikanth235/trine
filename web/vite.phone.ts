// The page for the owner's phone, as files for any website: see phone.sh.
import { createHash } from "node:crypto";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { defineConfig, mergeConfig } from "vite";
import dashboard from "./vite.config";

const { version } = JSON.parse(readFileSync(join(import.meta.dirname, "package.json"), "utf8"));
// iroh's public relays, unless this copy is for a server with a relay of its own.
const relay = process.env.TRINE_RELAY ? new URL(process.env.TRINE_RELAY).origin : "";
const relays = (relay ? [relay] : ["https://*.iroh.link"]).flatMap((at) => [at, at.replace("http", "ws")]);
// It talks to its own files and to relays, and to nothing else.
const rules = [
  "default-src 'none'",
  "script-src 'self' 'wasm-unsafe-eval'",
  ...["style-src", "font-src", "img-src", "manifest-src", "worker-src"].map((what) => what + " 'self'"),
  ["connect-src 'self'", ...relays].join(" "),
  "base-uri 'none'",
  "form-action 'none'",
  "require-trusted-types-for 'script'",
  "trusted-types worker",
].join("; ");
const own = join(import.meta.dirname, "src/phone/public");

export default mergeConfig(
  dashboard,
  defineConfig({
    root: "src/phone",
    base: "./",
    publicDir: "../../public",
    build: { outDir: "../../phone", emptyOutDir: true },
    define: { VERSION: JSON.stringify(version), RELAY: JSON.stringify(relay) },
    plugins: [
      {
        name: "phone",
        apply: "build",
        transformIndexHtml: () => [{ tag: "meta", attrs: { "http-equiv": "Content-Security-Policy", content: rules }, injectTo: "head-prepend" }],
        buildStart() {
          for (const fileName of readdirSync(own)) this.emitFile({ type: "asset", fileName, source: readFileSync(join(own, fileName)) });
        },
        writeBundle({ dir }) {
          const files = readdirSync(dir!, { recursive: true, encoding: "utf8" })
            .filter((file) => file.includes(".") && file !== "sw.js")
            .sort();
          const hash = createHash("sha256");
          for (const file of files) hash.update(readFileSync(join(dir!, file)));
          const list = files.map((file) => (file === "index.html" ? "./" : file));
          const worker = readFileSync(join(import.meta.dirname, "src/phone/sw.js"), "utf8")
            .replace("HASH", hash.digest("hex").slice(0, 12))
            .replace('["LIST"]', JSON.stringify(list));
          writeFileSync(join(dir!, "sw.js"), worker);
        },
      },
    ],
  }),
);
