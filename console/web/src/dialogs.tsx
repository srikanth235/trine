import { useState } from "react";
import { api, type Release, type Settings, type VM } from "./api";
import { change, configurable, copiesOf, installed, isNewer, live, mib, promised, when } from "./model";
import { go } from "./route";
import { useConsole, useOperate } from "./state";
import { AppIcon, Ask, Field, Input, Tick } from "./ui";

const icon = (v: VM) => <AppIcon app={v.app} id={v.id} size={48} />;
const releaseNote = (r: Release) => (
  <p className="release">
    {mib(r.guest_mib)} guest RAM, {mib(r.limit_mib)} cap, {mib(r.disk_mib)} disk
    <br />
    Read-only root, sha256 {r.image_sha256.slice(0, 14)}…
  </p>
);

export function RestartDialog({ vm }: { vm: VM }) {
  const operate = useOperate();
  return (
    <Ask title={"Restart " + vm.name + "?"} icon={icon(vm)} word="Restart" body="It’s unavailable for a few seconds. Its data disk is untouched." run={() => void operate(vm, "restart")} />
  );
}
export function StopDialog({ vm }: { vm: VM }) {
  const operate = useOperate();
  return (
    <Ask
      title={"Stop " + vm.name + "?"}
      icon={icon(vm)}
      word="Stop"
      body={"It keeps its data disk" + (vm.policy ? " and stays stopped across boots until you start it." : ".")}
      run={() => void operate(vm, "stop")}
    />
  );
}
export function BackupDialog() {
  const { data, refresh } = useConsole();
  const included = installed(data).filter((v) => v.policy?.backup);
  return (
    <Ask
      title="Back up now?"
      word="Start backup"
      body="Apps pause one at a time and come back once their disk is saved. Stopped apps stay stopped."
      fine={included.map((v) => v.name).join(", ")}
      run={async () => {
        await api("backup", {});
        await refresh();
      }}
    />
  );
}
export function BlankDialog() {
  const { refresh, say } = useConsole();
  const [name, setName] = useState("");
  return (
    <Ask
      title="Add a blank microVM"
      word="Add it"
      body="Reserves a slot for a static site with 1 vCPU, 128 MiB of RAM and a private disk. You start it by hand, and it stays out of nightly backups."
      ready={!!name.trim()}
      run={async () => {
        await api("vms", { name: name.trim() });
        await refresh();
        say(name.trim() + " is ready to start.");
      }}
    >
      <Name value={name} change={setName} />
    </Ask>
  );
}
const Name = ({ value, change }: { value: string; change: (v: string) => void }) => (
  <Field label="Name">
    <Input autoFocus required maxLength={36} placeholder="Personal notes" value={value} onChange={(e) => change(e.target.value)} />
  </Field>
);
/** Installs a new site, or copies `from`. */
export function InstallDialog({ release, from }: { release: Release; from?: VM }) {
  const { data, submit } = useConsole();
  const room = data.budget - promised(data);
  const fits = release.limit_mib <= room;
  const [name, setName] = useState("");
  const [autostart, setAutostart] = useState(fits);
  const [backup, setBackup] = useState(true);
  return (
    <Ask
      title={from ? "Clone " + from.name : "Install Zola"}
      icon={<AppIcon app="Zola" id={from?.id} size={48} />}
      word={from ? "Clone" : "Install"}
      body={
        from
          ? "It stops briefly while Trine copies its disk, then starts again. The copy runs on its own with Zola " + release.version + "."
          : "A static site in its own microVM, with one CPU, its own disk and no access to your network or other apps."
      }
      fine={fits ? undefined : "Only " + mib(room) + " of the boot budget is left, so you’ll start this one by hand after the Pi restarts. Lower another app’s cap to make room."}
      ready={!!name.trim()}
      run={async () => {
        const job = { name: name.trim(), backup, autostart };
        await submit(
          (from ? "Cloning " + from.name : "Installing " + job.name),
          from ? { kind: "clone", id: from.id, ...job } : { kind: "install", ...job },
          from?.id,
        );
        go("apps");
      }}
    >
      {releaseNote(release)}
      <Name value={name} change={setName} />
      <div className="ticks">
        <Tick checked={autostart} disabled={!fits} change={setAutostart}>
          Start at boot
        </Tick>
        <Tick checked={backup} change={setBackup}>
          Nightly copies
        </Tick>
      </div>
    </Ask>
  );
}
export function VersionDialog({ vm, to }: { vm: VM; to: Release }) {
  const { data, submit } = useConsole();
  const newer = isNewer(data, vm, to);
  return (
    <Ask
      title={newer ? "Update " + vm.name + "?" : "Roll " + vm.name + " back?"}
      icon={icon(vm)}
      word={newer ? "Update" : "Roll back"}
      body="It restarts on the other release with the same disk. Trine checks the image before it stops the app, and puts the old release back if the new one doesn’t start."
      fine={!to.packaged && configurable(vm) ? "This release can’t take custom variables or shared secrets. Remove them first." : undefined}
      run={() => submit((newer ? "Updating " : "Rolling back ") + vm.name, { kind: "update", id: vm.id, image: to.image_sha256 }, vm.id)}
    >
      <p className="release">
        {change(vm.policy!, to)}
        <br />
        sha256 {to.image_sha256.slice(0, 14)}…
      </p>
    </Ask>
  );
}
export function RestoreDialog({ vm, copy }: { vm: VM; copy?: string }) {
  const { data, submit } = useConsole();
  const copies = copiesOf(data, vm);
  const [snapshot, setSnapshot] = useState(copy ?? copies[0]?.id ?? "");
  return (
    <Ask
      title={"Restore " + vm.name}
      icon={icon(vm)}
      word="Restore"
      body={
        "Trine checks the saved disk, then swaps it in. Changes since the copy are set aside, and you can undo the latest restore. " +
        (vm.state === "inactive" ? "It stays stopped until you start it." : "It’s unavailable for a moment.")
      }
      ready={!!snapshot}
      run={() => submit("Restoring " + vm.name, { kind: "restore", id: vm.id, snapshot }, vm.id)}
    >
      <Field label="Recovery point">
        <select value={snapshot} onChange={(e) => setSnapshot(e.target.value)}>
          {copies.map((s) => (
            <option key={s.id} value={s.id}>
              {when(Date.parse(s.time))} ({s.id.slice(0, 8)})
            </option>
          ))}
        </select>
      </Field>
    </Ask>
  );
}
export function UndoDialog({ vm }: { vm: VM }) {
  const { submit } = useConsole();
  return (
    <Ask
      title="Undo the last restore?"
      icon={icon(vm)}
      word="Undo restore"
      body={"Swaps " + vm.name + " back to the disk it had before. " + (vm.state === "inactive" ? "It stays stopped." : "It stops briefly.")}
      run={() => submit("Undoing the restore", { kind: "undo", id: vm.id }, vm.id)}
    />
  );
}
export function RemoveDialog({ vm }: { vm: VM }) {
  const { submit } = useConsole();
  return (
    <Ask
      title={"Remove " + vm.name + "?"}
      icon={icon(vm)}
      word="Remove"
      danger
      body="It stops and leaves startup. Its disk, slot and backup setting stay, so you can reattach it."
      run={async () => {
        await submit("Removing " + vm.name, { kind: "archive", id: vm.id, archived: true }, vm.id);
        go("apps");
      }}
    />
  );
}
export function ReattachDialog({ vm }: { vm: VM }) {
  const { submit } = useConsole();
  return (
    <Ask
      title={"Reattach " + vm.name + "?"}
      icon={icon(vm)}
      word="Reattach"
      body="Brings the site back with its preserved disk. Start it by hand when you’re ready."
      run={() => submit("Reattaching " + vm.name, { kind: "archive", id: vm.id, archived: false }, vm.id)}
    />
  );
}

const links = {
  connect: {
    title: "Let Git send mail?",
    word: "Allow mail",
    label: "Opening the mail connection",
    body: "Trine makes a dedicated credential for Forgejo in Local mail. Both restart. Mail still can’t reach Git.",
  },
  disconnect: {
    title: "Revoke Git’s mail access?",
    word: "Revoke",
    label: "Closing the mail connection",
    body: "Closes the connection, revokes the credential and removes it from Git. Both restart.",
  },
  rotate: {
    title: "Rotate the mail credential?",
    word: "Rotate",
    label: "Rotating the mail credential",
    body: "Git gets a new password for Local mail and the old one stops working. Both restart.",
  },
  probe: {
    title: "Test the mail connection?",
    word: "Test",
    label: "Testing the mail connection",
    body: "Checks the private address, signs in from Git over STARTTLS, and confirms mail can’t reach Git. No email is sent.",
  },
};
export function LinkDialog({ kind }: { kind: keyof typeof links }) {
  const { submit } = useConsole();
  const l = links[kind];
  return <Ask title={l.title} word={l.word} danger={kind === "disconnect"} body={l.body} run={() => submit(l.label, { kind }, 3)} />;
}

type Secret = Settings["secrets"][number];
/** Says which apps a change restarts now and which pick it up later. */
export function restartNote(vms: VM[], ids: number[]) {
  const hit = vms.filter((v) => ids.includes(v.id));
  const names = (on: boolean) => hit.filter((v) => live(v) === on).map((v) => v.name).join(", ");
  return [names(true) && "Restarts " + names(true) + ".", names(false) && "Applies when you next start " + names(false) + "."].filter(Boolean).join(" ") || "No app restarts.";
}
export function SecretDialog({ op, secret, vm, revision }: { op: "create" | "grant" | "rotate" | "revoke" | "delete"; secret?: Secret; vm?: VM; revision: number }) {
  const { data, submit } = useConsole();
  const open = installed(data).filter((v) => configurable(v) && !secret?.grants[v.id]);
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [variable, setVariable] = useState("");
  const [target, setTarget] = useState(open.find((v) => v.app === "OpenCode")?.id ?? open[0]?.id ?? 0);
  const title = secret?.name ?? "";
  const text = {
    create: { title: "New shared secret", word: "Create", label: "Saving " + name, body: "It starts with no app access. Its value stays hidden after you save it, and is encrypted on the Pi and in backups." },
    grant: { title: "Grant " + title, word: "Grant", label: "Granting " + title, body: "Code running in that app can read the value. Grant it only to apps you trust." },
    rotate: { title: "Rotate " + title, word: "Rotate", label: "Rotating " + title, body: "Every app with access gets the new value. Revoke the old key at the provider once this works." },
    revoke: { title: "Take " + title + " from " + vm?.name + "?", word: "Revoke", label: "Revoking " + title, body: "It loses " + (vm && secret?.grants[vm.id]) + ". Copies the app already saved may remain." },
    delete: { title: "Delete " + title + "?", word: "Delete", label: "Deleting " + title, body: "Removes the value from the live store. Older backups may still hold it." },
  }[op];
  const edit = {
    create: { name, value },
    grant: { name: title, id: target, variable },
    rotate: { name: title, value },
    revoke: { name: title, id: vm?.id },
    delete: { name: title },
  }[op];
  const affected = op === "rotate" ? Object.keys(secret!.grants).map(Number) : op === "grant" ? [target] : op === "revoke" ? [vm!.id] : [];
  return (
    <Ask
      title={text.title}
      icon={vm && icon(vm)}
      word={text.word}
      danger={op === "revoke" || op === "delete"}
      body={text.body}
      fine={restartNote(data.vms, affected)}
      ready={op === "create" ? !!name && !!value : op === "rotate" ? !!value : op === "grant" ? !!variable && !!target : true}
      run={() => submit(text.label, { kind: "settings", revision, edit: { op, ...edit } }, vm?.id ?? (op === "grant" ? target : undefined))}
    >
      {op === "create" && (
        <Field label="Secret name">
          <Input autoFocus maxLength={48} placeholder="model-key" value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
      )}
      {(op === "create" || op === "rotate") && (
        <Field label="Secret value">
          <Input type="password" autoComplete="new-password" value={value} onChange={(e) => setValue(e.target.value)} />
        </Field>
      )}
      {op === "grant" && (
        <>
          <Field label="App">
            <select value={target} onChange={(e) => setTarget(Number(e.target.value))}>
              {open.map((v) => (
                <option key={v.id} value={v.id}>
                  {v.name}
                </option>
              ))}
            </select>
          </Field>
          <Field label="Environment variable">
            <Input maxLength={96} placeholder="ANTHROPIC_API_KEY" value={variable} onChange={(e) => setVariable(e.target.value)} />
          </Field>
        </>
      )}
    </Ask>
  );
}
export function RemoveFileDialog({ path, vm, revision, done }: { path: string; vm: VM; revision: number; done: () => void }) {
  const { data, submit } = useConsole();
  return (
    <Ask
      title={"Remove " + path + "?"}
      icon={icon(vm)}
      word="Remove"
      danger
      body="Takes the file out of OpenCode and discards Trine’s copy."
      fine={restartNote(data.vms, [vm.id])}
      run={async () => {
        await submit("Removing " + path, { kind: "settings", revision, edit: { op: "delete_file", path } }, vm.id);
        done();
      }}
    />
  );
}
