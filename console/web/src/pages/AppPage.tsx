import { useEffect, useState } from "react";
import { api, type VM } from "../api";
import { glyphs } from "../art";
import { InstallDialog, ReattachDialog, RemoveDialog, RestoreDialog, UndoDialog, VersionDialog } from "../dialogs";
import { SLOTS, about, address, bytes, configurable, copiesOf, isNewer, kib, live, mib, packageOf, releases, tied, when } from "../model";
import { link, useRoute } from "../route";
import { useConsole } from "../state";
import { AppIcon, Button, Controls, Facts, Glyph, HealthWord, OpenOrStart, Problem } from "../ui";
import { kind } from "./Apps";
import { atBoot } from "./Backups";
import { Meter, swap } from "./Box";
import { ConfigFiles } from "./ConfigFiles";
import { Environment } from "./Environment";
import { Mailbox } from "./Mailbox";
import { PolicySettings } from "./PolicySettings";

const tabsFor = (v: VM): [string, string][] => [
  ["", "Overview"],
  ...(v.app === "Stalwart" ? ([["mailbox", "Mailbox"]] as [string, string][]) : []),
  ...(v.policy ? ([["settings", "Settings"]] as [string, string][]) : []),
  ...(configurable(v) ? ([["environment", "Environment"]] as [string, string][]) : []),
  ...(v.app === "OpenCode" ? ([["files", "Config files"]] as [string, string][]) : []),
  ...(v.policy ? ([["copies", "Copies"], ["versions", "Versions"]] as [string, string][]) : []),
  ["logs", "Logs"],
];

export function AppPage({ id }: { id: number }) {
  const { data, blocked, show } = useConsole();
  const { tab: wanted } = useRoute();
  const vm = data.vms.find((v) => v.id === id);
  if (!vm)
    return (
      <p>
        There’s no app in that slot. <a href={link("apps")}>Go to your apps</a>
      </p>
    );
  if (vm.policy?.archived)
    return (
      <section className="hero">
        <AppIcon app={vm.app} id={vm.id} size={84} />
        <div>
          <h1>{vm.name}</h1>
          <p>Removed. Its disk and slot are kept.</p>
        </div>
        <Button kind="primary" disabled={blocked} onClick={() => show(<ReattachDialog vm={vm} />)}>
          Reattach
        </Button>
      </section>
    );
  const tabs = tabsFor(vm);
  const tab = tabs.some(([t]) => t === wanted) ? wanted : "";
  return (
    <>
      <a className="back phone-only" href={link("apps")}>
        <Glyph d={glyphs.back} size={16} />
        Apps
      </a>
      <section className="hero">
        <AppIcon app={vm.app} id={vm.id} size={84} />
        <div>
          <h1>{vm.name}</h1>
          <p>
            <HealthWord vm={vm} /> <span>{kind(vm)}</span>
          </p>
        </div>
        <div className="controls">
          <Controls vm={vm} />
          <OpenOrStart vm={vm} kind="primary" />
        </div>
      </section>
      <nav className="tabs" aria-label={vm.name}>
        {tabs.map(([t, name]) => (
          <a key={t} href={link("apps", vm.id, t)} aria-current={t === tab ? "page" : undefined}>
            {name}
          </a>
        ))}
      </nav>
      {tab === "" && <Overview vm={vm} />}
      {tab === "mailbox" && <Mailbox vm={vm} />}
      {tab === "settings" && <PolicySettings vm={vm} />}
      {tab === "environment" && <Environment vm={vm} />}
      {tab === "files" && <ConfigFiles vm={vm} />}
      {tab === "copies" && <Copies vm={vm} />}
      {tab === "versions" && <Versions vm={vm} />}
      {tab === "logs" && <Logs vm={vm} />}
    </>
  );
}

function Overview({ vm }: { vm: VM }) {
  const { data, blocked, show } = useConsole();
  const g = vm.cgroup;
  const cap = Number(g?.max);
  const share = g && cap > 0 ? Math.min(100, Math.round((g.current * 100) / cap)) : 0;
  const zola = packageOf(data, "Zola");
  const copies = copiesOf(data, vm).length;
  const url = address(vm);
  return (
    <>
      {vm.state === "failed" && (
        <section className="needs-you">
          <h2>{vm.result === "oom-kill" ? "It ran out of memory" : "It stopped working"}</h2>
          <p>
            {vm.result === "oom-kill" && vm.policy ? "It hit its " + mib(vm.policy.limit_mib) + " cap. Raise the cap in Settings, then start it. " : "Check the logs, then start it. "}
            {copies > 0 && "If its data is damaged, restore a copy."}
          </p>
        </section>
      )}
      <div className="two">
        <section>
          <h3>Right now</h3>
          {g && (
            <div>
              <div className="between">
                <span>
                  <strong>{bytes(g.current)}</strong> charged
                </span>
                <span className="mute">{cap > 0 ? bytes(cap) + " cap" : "No cap"}</span>
              </div>
              {cap > 0 && <Meter share={share} label="Memory charged against the cap" />}
            </div>
          )}
          <Facts
            rows={[
              ["Memory in use", live(vm) ? kib(vm.pss) + " PSS" : "None"],
              ["Peak", bytes(g?.peak ?? null)],
              ["Swap", g ? swap(g.swapMax) : "–"],
              ["Process ID", vm.pid || "–"],
              ["Restarts", vm.restarts ?? "–"],
              ["At boot", atBoot(vm)],
              ["After a crash", vm.policy?.restart ? "Restarts" : "Stays down"],
            ]}
          />
        </section>
        <section>
          <h3>What’s running</h3>
          <Facts
            rows={[
              ["App", vm.app + (vm.policy ? " " + vm.policy.version : "")],
              ["Runs in", "VM " + String(vm.id).padStart(2, "0") + ", 1 vCPU, " + mib(vm.assigned)],
              ["Disk", vm.policy ? mib(vm.policy.disk_mib) : "16 MiB"],
              ["Address", vm.app === "Stalwart" ? "IMAP 127.0.0.1:1143, SMTP 127.0.0.1:1587" : vm.app === "Zola" ? "Opens through this console" : url.replace(/^http:\/\/|\/$/g, "")],
              ["Can reach", about[vm.app].reach],
              ["Nightly copy", !vm.policy ? "No, it was added by hand" : vm.policy.backup ? "Yes, " + copies + " kept" : "No"],
              ...(vm.policy ? ([["Image", "sha256 " + vm.policy.image_sha256.slice(0, 14) + "…"]] as [string, string][]) : []),
            ]}
          />
        </section>
      </div>
      {vm.app === "Zola" && vm.policy && (
        <section>
          <div className="actions">
            <Button disabled={blocked || !vm.healthy || !zola || data.vms.length >= SLOTS} onClick={() => show(<InstallDialog release={zola!} from={vm} />)}>
              Clone this site
            </Button>
            {vm.id > 5 && (
              <Button kind="danger" disabled={blocked} onClick={() => show(<RemoveDialog vm={vm} />)}>
                Remove, keep the disk
              </Button>
            )}
          </div>
          {!vm.healthy && <p className="mute">Start it to clone it.</p>}
        </section>
      )}
    </>
  );
}

const TiedNote = () => (
  <p className="note">
    The mail connection ties Git and Local mail together. <a href={link("access")}>Revoke it in Access</a> before you change either one.
  </p>
);
function Copies({ vm }: { vm: VM }) {
  const { data, blocked, show } = useConsole();
  const copies = copiesOf(data, vm);
  const off = blocked || tied(data, vm);
  return (
    <section className="narrow">
      {tied(data, vm) && <TiedNote />}
      {vm.undo && (
        <div className="note between">
          <span>The disk from before your last restore is still here.</span>
          <Button kind="primary" disabled={off} onClick={() => show(<UndoDialog vm={vm} />)}>
            Undo the restore
          </Button>
        </div>
      )}
      <p className="mute">{copies.length ? "Restoring swaps this app’s disk and leaves the rest of the box alone." : "No copies yet. The next backup runs at " + data.schedule.daily + "."}</p>
      <div>
        {copies.map((s) => (
          <div key={s.id} className="line">
            <span>
              <strong>{when(Date.parse(s.time))}</strong>
              <code>{s.id.slice(0, 16)}</code>
            </span>
            <Button disabled={off} aria-label={"Restore " + when(Date.parse(s.time))} onClick={() => show(<RestoreDialog vm={vm} copy={s.id} />)}>
              Restore
            </Button>
          </div>
        ))}
      </div>
    </section>
  );
}
function Versions({ vm }: { vm: VM }) {
  const { data, blocked, show } = useConsole();
  const off = blocked || !vm.healthy || tied(data, vm);
  return (
    <section className="narrow">
      {tied(data, vm) && <TiedNote />}
      <p className="mute">{!vm.healthy ? "Start it to change its version." : "Changing the version keeps the data disk. Trine checks the image first and rolls back if the app doesn’t start."}</p>
      <div>
        {[...releases(data, vm)]
          .reverse()
          .map((r) => (
            <div key={r.image_sha256} className="line">
              <span>
                <strong>{r.version}</strong>
                <code>sha256 {r.image_sha256.slice(0, 16)}…</code>
              </span>
              {r.image_sha256 === vm.policy?.image_sha256 ? (
                <strong className="good">Running</strong>
              ) : (
                <Button disabled={off} onClick={() => show(<VersionDialog vm={vm} to={r} />)}>
                  {isNewer(data, vm, r) ? "Update" : "Roll back"}
                </Button>
              )}
            </div>
          ))}
      </div>
    </section>
  );
}
function Logs({ vm }: { vm: VM }) {
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [round, setRound] = useState(0);
  useEffect(() => {
    let current = true;
    setError("");
    api<{ text: string }>("vms/" + vm.id + "/logs").then(
      (r) => current && setText(r.text),
      (e: Error) => current && setError(e.message),
    );
    return () => {
      current = false;
    };
  }, [vm.id, round]);
  return (
    <section>
      <div className="between">
        <span className="mute">Latest 36 journal entries from this boot</span>
        <Button onClick={() => setRound(round + 1)}>Refresh</Button>
      </div>
      <Problem>{error}</Problem>
      <pre className="logs" tabIndex={0} aria-label={"Logs for " + vm.name}>
        {text === null ? (error ? "" : "Reading the journal…") : text || "Nothing logged since the Pi started."}
      </pre>
    </section>
  );
}
