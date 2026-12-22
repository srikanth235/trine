import { useState } from "react";
import type { VM } from "../api";
import { MAX_CAP, bytes, mib, minCap, promised } from "../model";
import { useConsole } from "../state";
import { AuthError } from "../api";
import { Button, Problem } from "../ui";

type Draft = { limit_mib: number; weight: number; autostart: boolean; restart: boolean; backup: boolean };
const weights: [number, string][] = [
  [25, "Background"],
  [100, "Normal"],
  [400, "High"],
];
export function PolicySettings({ vm }: { vm: VM }) {
  const { data, blocked, submit } = useConsole();
  const p = vm.policy!;
  const saved: Draft = { limit_mib: p.limit_mib, weight: p.weight ?? 100, autostart: p.autostart, restart: p.restart, backup: p.backup };
  const [edits, setEdits] = useState<Partial<Draft>>({});
  const [error, setError] = useState("");
  const d = { ...saved, ...edits };
  const set = (e: Partial<Draft>) => setEdits({ ...edits, ...e });
  const min = minCap(vm);
  const changed = (Object.keys(saved) as (keyof Draft)[]).some((k) => d[k] !== saved[k]);
  const bad = !(d.limit_mib >= min && d.limit_mib <= MAX_CAP);
  const over = promised(data) - (p.autostart ? p.limit_mib : 0) + (d.autostart ? d.limit_mib : 0) - data.budget;
  const checks: ["autostart" | "restart" | "backup", string, string][] = [
    ["autostart", "Start at boot", "Counts " + mib(d.limit_mib || 0) + " against the boot budget."],
    ["restart", "Restart after a crash", "Up to four starts in three minutes."],
    ["backup", "Nightly copies", "It pauses briefly at " + data.schedule.daily + "."],
  ];
  return (
    <form
      className="stack"
      onSubmit={async (e) => {
        e.preventDefault();
        setError("");
        try {
          await submit("Saving settings for " + vm.name, { kind: "configure", id: vm.id, ...d }, vm.id);
        } catch (e) {
          if (!(e instanceof AuthError)) setError((e as Error).message);
        }
      }}
    >
      <div className="two">
        <section>
          <h3>Memory cap</h3>
          <p className="mute">
            Covers the VM and its overhead. {vm.cgroup?.peak ? "Its peak so far is " + bytes(vm.cgroup.peak) + ". " : ""}Lowering it can interrupt a busy app.
          </p>
          <div className="cap">
            <input type="range" aria-label="Memory cap slider" min={min} max={MAX_CAP} step={32} value={d.limit_mib || min} onChange={(e) => set({ limit_mib: Number(e.target.value) })} />
            <input type="number" aria-label="Memory cap in MiB" min={min} max={MAX_CAP} value={d.limit_mib || ""} onChange={(e) => set({ limit_mib: Number(e.target.value) })} />
            MiB
          </div>
          <fieldset>
            <legend>Priority</legend>
            <p className="mute">Sets the CPU share when apps compete. High also protects half the guest RAM from reclaim.</p>
            <div className="ticks">
              {weights.map(([w, name]) => (
                <label key={w} className="tick">
                  <input type="radio" name="weight" checked={d.weight === w} onChange={() => set({ weight: w })} />
                  {name}
                </label>
              ))}
            </div>
          </fieldset>
        </section>
        <section>
          <h3>Behaviour</h3>
          <div>
            {checks.map(([k, name, line]) => (
              <label key={k} className="line option">
                <input type="checkbox" checked={d[k]} onChange={(e) => set({ [k]: e.target.checked })} />
                <span>
                  <strong>{name}</strong>
                  <small>{line}</small>
                </span>
              </label>
            ))}
          </div>
        </section>
      </div>
      <Problem>{error}</Problem>
      <div className="actions">
        <Button type="submit" kind="primary" disabled={blocked || !changed || bad || over > 0}>
          Save settings
        </Button>
        {changed && <Button onClick={() => setEdits({})}>Discard edits</Button>}
        <span className="mute">{bad ? "Choose between " + min + " and " + MAX_CAP + " MiB." : over > 0 ? mib(over) + " over the boot budget." : changed ? "Unsaved changes" : ""}</span>
      </div>
    </form>
  );
}
