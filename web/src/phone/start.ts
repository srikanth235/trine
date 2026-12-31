// The page may load itself once more before it can show apps. So this comes before the address is read.
import { prepare } from "./window";

type Trusted = { createPolicy: (name: string, rules: { createScriptURL: () => string }) => { createScriptURL: (url: string) => string } };
const worker = (window as { trustedTypes?: Trusted }).trustedTypes?.createPolicy("worker", { createScriptURL: () => "sw.js" });
void navigator.serviceWorker?.register(worker?.createScriptURL("sw.js") ?? "sw.js").catch(() => {});

void prepare().then(() => import("./main"));
