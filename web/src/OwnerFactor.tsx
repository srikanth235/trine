import { useState } from "react";
import { ask } from "./api";
import { Button, Field, Input, Problem } from "./ui";

type Enrollment = { key: string; qr: string[] };
type Settings = { enabled: boolean; remaining: number };

export function OwnerFactor() {
  const [settings, update] = useState<Settings | null>(null);
  const [enrollment, enroll] = useState<Enrollment | null>(null);
  const [recovery, show] = useState<string[]>([]);
  const [password, sign] = useState("");
  const [code, enter] = useState("");
  const [error, warn] = useState("");
  const [busy, working] = useState(false);
  const action = !settings ? "status" : settings.enabled ? "disable" : enrollment ? "enable" : "setup";
  const close = () => {
    enroll(null);
    show([]);
    sign("");
    enter("");
    warn("");
    update(null);
  };
  return (
    <section className="decision">
      <h2>Owner authenticator</h2>
      <p>Require a private code for sensitive changes. You can use a desktop authenticator offline. Never send these codes to an agent.</p>
      {recovery.length ? (
        <>
          <h3>Save these recovery codes privately</h3>
          <p>Each works once. You won’t see this list again.</p>
          <pre>{recovery.join("\n")}</pre>
          <Button onClick={close}>I saved the codes</Button>
        </>
      ) : (
        <form
          autoComplete="off"
          onSubmit={async (event) => {
            event.preventDefault();
            if (busy) return;
            working(true);
            warn("");
            const request = { op: "owner_factor" as const, mode: action, password, code };
            enter("");
            try {
              if (action === "disable") {
                await ask("done", request);
                close();
                update({ enabled: false, remaining: 0 });
              } else {
                const { data } = await ask("report", request);
                if (action === "status") update(data as Settings);
                if (action === "setup") enroll(data as Enrollment);
                if (action === "enable") {
                  sign("");
                  enroll(null);
                  show((data as { recovery: string[] }).recovery);
                }
              }
            } catch (e) {
              warn((e as Error).message);
            } finally {
              working(false);
            }
          }}
        >
          {settings && (
            <>
              <p>{settings.enabled ? `Enabled. ${settings.remaining} recovery codes left. Disabling removes this extra check.` : "Enter your Trine password to set up an authenticator."}</p>
              <Field label="Owner password">
                <Input type="password" required value={password} onChange={(e) => sign(e.target.value)} />
              </Field>
            </>
          )}
          {enrollment && (
            <>
              <p>Scan within ten minutes or enter this key manually. Keep it private.</p>
              <svg role="img" aria-label="Authenticator setup QR code" width="220" height="220" viewBox={`0 0 ${enrollment.qr.length} ${enrollment.qr.length}`} shapeRendering="crispEdges">
                <rect width="100%" height="100%" fill="white" />
                {enrollment.qr.map((row, y) =>
                  [...row].map((bit, x) => bit === "1" && <rect key={x} x={x} y={y} width={1} height={1} fill="black" />),
                )}
              </svg>
              <p><code>{enrollment.key}</code></p>
            </>
          )}
          {(settings?.enabled || enrollment) && (
            <Field label={enrollment ? "Six-digit authenticator code" : "Authenticator or recovery code"}>
              <Input type="password" autoComplete="one-time-code" required value={code} onChange={(e) => enter(e.target.value)} />
            </Field>
          )}
          <Problem>{error}</Problem>
          <div className="actions">
            <Button type="submit" disabled={busy}>
              {{ status: "Authenticator settings", setup: "Set up authenticator", enable: "Verify and enable", disable: "Disable authenticator" }[action]}
            </Button>
            {settings && <Button type="button" disabled={busy} onClick={close}>Close</Button>}
          </div>
        </form>
      )}
    </section>
  );
}
