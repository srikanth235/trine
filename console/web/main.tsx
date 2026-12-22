import { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { Button } from "@base-ui/react/button";
import { Dialog } from "@base-ui/react/dialog";
import {
  Activity,
  ArrowRight,
  Box,
  Check,
  ChevronRight,
  CircleAlert,
  Cpu,
  ExternalLink,
  FileText,
  Mail,
  GitBranch,
  HardDrive,
  KeyRound,
  LayoutDashboard,
  LogOut,
  MemoryStick,
  Moon,
  Play,
  Plus,
  RotateCw,
  Rss,
  Square,
  Sun,
  Terminal,
  X,
} from "lucide-react";
import { Settings } from "./Settings";
import "./style.css";

type Policy = { archived?:boolean; weight?:number; packaged:boolean; profile:string; image_sha256:string; guest_mib:number; version:string; limit_mib:number; disk_mib:number; autostart:boolean; restart:boolean; backup:boolean };
type VM = {
  undo:boolean;
  policy: Policy | null;
  paused: boolean;
  restarts: number | null;
  app: "Zola" | "Forgejo" | "Stalwart" | "Miniflux" | "OpenCode";
  id: number;
  name: string;
  state: string;
  assigned: number;
  pss: number | null;
  healthy: boolean;
  result: string | null;
  cgroup: {
    current: number;
    peak: number | null;
    max: string;
    swapMax: string | null;
  } | null;
  pid: number | null;
};
type Entry = { name: string; action: string; result: string; at: number };
type Snapshot = {
  history:Point[];
  working:boolean;
  task:null|{phase:string;message:string;at:number};
  network:null|{enabled:boolean;forward:string;reverse:string;generation:number;tested:number;changed:number};
  snapshots:null|{id:string;time:string;apps:number[];controller:boolean}[];
  catalog:null|Policy[];
  schedule: { daily:string; keep:number; reserve_mib:number };
  backup: null | {engine:string;phase:string; last?:number; bytes?:number; sets?:number; slot?:number; count:number; total:number};
  total: number;
  available: number;
  temp: number | null;
  vms: VM[];
  events: Entry[];
};
type Sheet = { kind: "backup" } | { kind: "create" } | { kind: "stop" | "restart" | "logs"; vm: VM };
type Point = { time: number; host: number; workers: number | null };
const pages = ["Overview", "MicroVMs", "Memory", "Activity", "Mail","Autonomy","Apps"];
const icons = [LayoutDashboard, Box, MemoryStick, Activity, Mail, HardDrive, KeyRound];
const ticket = location.hash.slice(1);
if (ticket) history.replaceState(null, "", "/");
const live = (v: VM) => !!v.pid;
const mib = (v: number | null) =>
  v === null ? "—" : (v / 1024).toFixed(1) + " MiB";
const gib = (v: number) => (v / 1048576).toFixed(2) + " GiB";
const totalPss = (vms: VM[]) =>
  vms.some((v) => live(v) && v.pss === null)
    ? null
    : vms.reduce((n, v) => n + (v.pss ?? 0), 0);
const label = (v: VM) =>
  v.state === "active"
    ? v.healthy
      ? "Healthy"
      : "No response"
    : v.state === "inactive"
      ? "Stopped"
      : v.state === "failed" && v.result === "oom-kill"
        ? "Out of memory"
        : v.state;

function RamBudget({ vm }: { vm: VM }) {
  const group = vm.cgroup;
  const limit = Number(group?.max);
  const bounded = Number.isFinite(limit) && limit > 0;
  const used = group ? Math.round((group.current * 100) / limit) : 0;
  return (
    <div className="budget">
      <div>
        <strong>{vm.name}</strong>
        <small>
          VM {vm.id} · {vm.assigned} MiB guest RAM
        </small>
      </div>
      {!group ? (
        <span className="amber">Cgroup readings unavailable</span>
      ) : (
        <div>
          <div className="caption">
            <span>{mib(group.current / 1024)} charged</span>
            <strong
              className={bounded ? (used >= 85 ? "amber" : "green") : "amber"}
            >
              {bounded ? limit / 1048576 + " MiB limit" : "Uncapped"}
            </strong>
          </div>
          {bounded && (
            <meter
              aria-label={vm.name + " cgroup memory"}
              value={group.current}
              min={0}
              max={limit}
            />
          )}
          <div className="caption">
            <span>
              Peak {mib(group.peak === null ? null : group.peak / 1024)}
            </span>
            <span>
              {group.swapMax === "0"
                ? "Swap off"
                : group.swapMax === null
                  ? "Swap unknown"
                  : group.swapMax === "max"
                    ? "Swap uncapped"
                    : "Swap limit " + mib(Number(group.swapMax) / 1024)}
            </span>
          </div>
        </div>
      )}
    </div>
  );
}
const Mark = () => (
  <div className="mark">
    <svg
      width="34"
      height="34"
      viewBox="0 0 36 36"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.65"
    >
      <circle cx="18" cy="18" r="15" />
      <path d="M18 3 5 25h26Z" />
      <path
        fill="currentColor"
        stroke="none"
        d="M18 12q0 6 5 6-5 0-5 6 0-6-5-6 5 0 5-6"
      />
    </svg>
    Trine
  </div>
);
class AuthError extends Error {}
async function api<T = unknown>(path: string, body?: object): Promise<T> {
  const r = await fetch("/api/" + path, {
    signal: AbortSignal.timeout(65000),
    ...(body
      ? {
          method: "POST",
          headers: { "Content-Type": "application/json", "X-Trine": "1" },
          body: JSON.stringify(body),
        }
      : {}),
  });
  if (r.status === 401) throw new AuthError((await r.json()).error);
  if (!r.ok)
    throw Error(
      (await r.json().catch(() => ({}))).error ||
        "Request failed. Check the SSH tunnel.",
    );
  return r.json();
}
function Chart({ points, workers, span=60000 }: { points: Point[]; workers: boolean; span?:number }) {
  const end = points.at(-1)?.time ?? 0;
  const max =
    Math.max(1024, ...points.map((p) => (workers ? p.workers : p.host) ?? 0)) *
    1.12;
  const series = points.map((p) => ({
    x: 400 - (end - p.time) *400 / span,
    y: workers ? p.workers : p.host,
    time: p.time,
  }));
  return (
    <svg
      className="chart"
      viewBox="0 0 405 72"
      preserveAspectRatio="none"
      aria-hidden
    >
      {[15, 40, 65].map((y) => (
        <path
          key={y}
          d={"M0 " + y + "H405"}
          stroke="currentColor"
          opacity=".12"
          strokeDasharray="3 4"
        />
      ))}
      {series.map(({ x, y, time }, i) => {
        if (y === null) return null;
        const prev = series[i - 1],
          h = 68 - (y / max) * 66;
        return (
          <g key={time}>
            {prev && prev.y !== null && time - prev.time < (span===60000 ? 6000 : 1200000) && (
              <line
                stroke="currentColor"
                strokeWidth="2.5"
                x1={prev.x}
                y1={68 - (prev.y / max) * 66}
                x2={x}
                y2={h}
              />
            )}
            <circle
              fill="currentColor"
              cx={x}
              cy={h}
              r={i === series.length - 1 ? 3.5 : 1.2}
            />
          </g>
        );
      })}
    </svg>
  );
}
type Letter = {
  id: string;
  subject: string;
  to: string;
  from: string;
  body: string;
  at: string;
  truncated: boolean;
};
type Folder = { address: string; messages: Letter[] };
const addresses = ["owner@trine.home.arpa", "notes@trine.home.arpa"];
function Mailbox({ disconnect }: { disconnect: () => void }) {
  const [account, setAccount] = useState(addresses[0]);
  const [password, setPassword] = useState("");
  const [box, setBox] = useState<Folder | null>(null);
  const [tab, setTab] = useState("inbox");
  const [selected, setSelected] = useState("");
  const [waiting, setWaiting] = useState(false);
  const [status, setStatus] = useState("");
  const [to, setTo] = useState(addresses[1]);
  const [subject, setSubject] = useState("");
  const [body, setBody] = useState("");
  async function load(action: string) {
    setStatus("");
    setWaiting(true);
    try {
      const auth = btoa(account + ":" + password);
      if (action === "send") {
        await api("mail", { auth, action, to, subject, body });
        setSubject("");
        setBody("");
        setTab("sent");
        action = "sent";
        setStatus("Message submitted to Stalwart.");
      }
      const folder = await api<Folder>("mail", { auth, action });
      setBox(folder);
      setTab(action);
      setSelected(folder.messages[0]?.id ?? "");
    } catch (e) {
      if (e instanceof AuthError) disconnect();
      else setStatus((e as Error).message);
    } finally {
      setWaiting(false);
    }
  }
  const item = box?.messages.find((v) => v.id === selected);
  const options = addresses.map((a) => <option key={a}>{a}</option>);
  const note = status && (
    <p className="warning" role="status">
      {status}
    </p>
  );
  if (!box)
    return (
      <section className="pad mailLogin">
        <h2>Local mailbox</h2>
        <p>
          Use <strong>Accounts.command</strong> on the Mac to copy the mailbox
          password. Messages stay on your Pi.
        </p>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void load("inbox");
          }}
        >
          <label>
            Mailbox
            <select
              value={account}
              onChange={(e) => {
                setAccount(e.target.value);
                setTo(addresses.find((a) => a !== e.target.value)!);
                setPassword("");
              }}
            >
              {options}
            </select>
          </label>
          <label>
            Mailbox password
            <input
              type="password"
              required
              autoComplete="off"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </label>
          {note}
          <Button className="primary" type="submit" disabled={waiting}>
            <Mail />
            {waiting ? "Opening…" : "Open inbox"}
          </Button>
        </form>
      </section>
    );
  return (
    <section>
      <div className="heading mailhead">
        <strong>{box.address}</strong>
        <Button
          disabled={waiting}
          onClick={() => {
            setBox(null);
            setPassword("");
            setStatus("");
            setSubject("");
            setBody("");
          }}
        >
          Close mailbox
        </Button>
      </div>
      <div className="mailnav">
        {["inbox", "sent"].map((name) => (
          <Button
            key={name}
            aria-current={tab === name ? "page" : undefined}
            disabled={waiting}
            onClick={() => void load(name)}
          >
            {name === "sent" ? "Sent" : "Inbox"}
          </Button>
        ))}
        <Button
          aria-label="Refresh mailbox"
          disabled={waiting || tab === "compose"}
          onClick={() => void load(tab)}
        >
          <RotateCw />
        </Button>
        <Button
          className="primary"
          disabled={waiting}
          onClick={() => {
            setTab("compose");
            setStatus("");
          }}
        >
          Compose
        </Button>
      </div>
      {note}
      {tab === "compose" ? (
        <form
          className="pad"
          onSubmit={(e) => {
            e.preventDefault();
            void load("send");
          }}
        >
          <label>
            Recipient
            <select value={to} onChange={(e) => setTo(e.target.value)}>
              {options}
            </select>
          </label>
          <label>
            Subject
            <input
              required
              value={subject}
              maxLength={120}
              onChange={(e) => setSubject(e.target.value)}
            />
          </label>
          <label>
            Message
            <textarea
              required
              rows={8}
              value={body}
              maxLength={4000}
              onChange={(e) => setBody(e.target.value)}
            />
          </label>
          <Button type="submit" disabled={waiting} className="primary">
            Send locally
          </Button>
        </form>
      ) : (
        <div className="letters">
          <div>
            {box.messages.map((m) => (
              <Button
                key={m.id}
                aria-current={m.id === selected ? "page" : undefined}
                onClick={() => setSelected(m.id)}
              >
                <strong>{m.subject || "No subject"}</strong>
                <small>{tab === "sent" ? m.to : m.from}</small>
              </Button>
            ))}
          </div>
          {item ? (
            <article className="pad">
              <h2>{item.subject || "No subject"}</h2>
              <p>
                {item.from} → {item.to}
              </p>
              <small>{new Date(item.at).toLocaleString()}</small>
              <pre>{item.body}</pre>
              {item.truncated && (
                <small>
                  Message shortened. Open via IMAP to read the rest.
                </small>
              )}
            </article>
          ) : (
            <p className="pad">No messages here yet.</p>
          )}
        </div>
      )}
      <small className="pad">
        Latest 30 messages · Plain text · Attachments available via IMAP
      </small>
    </section>
  );
}
function Budget({data}:{data:Snapshot}){
  const planned=data.vms.reduce((n,v)=>n+(v.policy?.autostart?v.policy.limit_mib:0),0);
  const head=Math.max(0,Math.min(3072-planned,Math.floor(data.available/1024)-512));
  return <section className="auto app-panel">
    <div className="heading"><h2>Capacity</h2><strong>{head} MiB to allocate</strong></div>
    <div className="app-line"><div><strong>{planned} of 3,072 MiB at boot</strong>
      <small>Trine keeps 512 MiB available for the Pi when starting an app. Stopping an idle VM releases its memory.</small></div>
      <small>Room for up to {Math.min(16-data.vms.length,Math.floor(head/192))} more Zola sites by RAM and slot count</small>
    </div>
    {data.vms.filter(v=>v.policy&&!v.policy.archived&&v.cgroup).map(v=>{
      const p=v.policy!, peak=Math.ceil((v.cgroup!.peak??v.cgroup!.current)/1048576);
      const target=Math.ceil(Math.max(peak*1.25,p.guest_mib+32,p.profile==="miniflux"?448:p.profile==="opencode"?768:0)/32)*32;
      return <div className="app-line" key={v.id}><strong>{v.name}</strong><small>{peak} MiB observed · {p.limit_mib} MiB cap · {target>p.limit_mib?"Review cap":"Within cap"} · Suggested {target} MiB</small></div>
    })}
    <div className="autofoot"><small>Suggestions allow 25% above the cgroup peak, rounded to 32 MiB, with a minimum for each guest. Changes are manual.</small></div>
  </section>
}
type Op={kind:"configure"|"clone"|"archive"|"restore"|"undo"|"update"|"install"|"connect"|"disconnect"|"rotate"|"probe";vm?:VM;release?:Policy;label:string};
function parseEnvFile(text:string){
  const vars = new Map<string,string>();
  for(const [i,row] of text.split(/\r?\n/).entries()){
    const line=row.trim();
    if(!line||line.startsWith("#"))continue;
    const match=/^([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$/.exec(line);
    if(!match)throw new Error("Use NAME=value on line "+(i+1)+".");
    const [,key,raw]=match;
    if(vars.has(key))throw new Error("Duplicate name on line "+(i+1)+".");
    const quoted=raw.startsWith('"')||raw.startsWith("'");
    if(quoted&&(raw.length<2||!raw.endsWith(raw[0])))throw new Error("Close the quote on line "+(i+1)+".");
    vars.set(key,quoted?raw.slice(1,-1):raw);
  }
  return Object.fromEntries(vars);
}

function Environment({vm,submit,close,blocked}:{vm:VM;submit:(body:object)=>Promise<void>;close:()=>void;blocked:boolean}){
  const [keys,setKeys]=useState<string[]|null>(null);
  const [name,setName]=useState(""),[value,setValue]=useState("");
  const [mode,setMode]=useState("single");
  const [removed,setRemoved]=useState<string[]>([]);
  const [error,setError]=useState(""),[busy,setBusy]=useState(false);
  useEffect(()=>{
    let alive=true;
    api<{names:string[]}>("vms/"+vm.id+"/environment").then(r=>{if(alive)setKeys(r.names)}).catch(()=>setError("Could not load saved names."));
    return ()=>{alive=false};
  },[vm.id]);
  const save=async()=>{
    setError("");
    try{
      const set=mode==="bulk"?parseEnvFile(value):name?{[name]:value}:{};
      if(!Object.keys(set).length&&!removed.length)throw Error("Enter a variable or mark a saved name for removal.");
      if(!keys||Object.keys(set).some(k=>!k||removed.includes(k)||!/^[_A-Za-z][_A-Za-z0-9]{0,95}$/.test(k)))throw Error("Use a valid name and undo its removal before replacing it.");
      if(new Set([...keys,...Object.keys(set)]).size-removed.length>48)throw Error("Up to 48 variables per VM.");
      if(Object.values(set).some(v=>v.includes("\0")||new TextEncoder().encode(v).length>8192))throw Error("Values must be 8 KiB or less and cannot contain NUL.");
      setBusy(true);
      await submit({kind:"environment",id:vm.id,set,remove:removed});
      setValue("");close();
    }catch(e){setError((e as Error).message==="Invalid maintenance request."?"Check for a reserved name or a request larger than 32 KiB.":(e as Error).message)}
    finally{setBusy(false)}
  };
  return <Dialog.Root open onOpenChange={v=>{if(!v&&!busy)close()}}>
    <Dialog.Portal><Dialog.Backdrop className="backdrop"/><Dialog.Popup className="dialog maintenance env-editor">
      <form autoComplete="off" onSubmit={e=>{e.preventDefault();void save()}}>
        <Dialog.Title>Environment · {vm.name}</Dialog.Title>
        <Dialog.Description>Only this app receives these values. Saved values stay hidden. Replace a value by entering the same name again.</Dialog.Description>
        {vm.id===6&&<div className="release">Provider keys are visible to code running in this VM. Use a dedicated key and trusted projects.</div>}
        <div className="env-list">{keys===null?"Loading names…":keys.length===0?"No custom variables":keys.map(k=>{
          const del=removed.includes(k);
          return <div key={k}>
            <code className={del?"deleted":""}>{k}</code>
            {!del&&<Button type="button" disabled={busy||!!value} onClick={()=>{setMode("single");setName(k)}}>Replace</Button>}
            <Button type="button" disabled={busy} aria-label={(del?"Undo removal ":"Remove ")+k} onClick={()=>setRemoved(del?removed.filter(x=>x!==k):[...removed,k])}>{del?"Undo":"Remove"}</Button>
          </div>
        })}</div>
        <label>Input format<select value={mode} disabled={busy||!!value} onChange={e=>{setMode(e.target.value);setName("");setError("")}}>
          <option value="single">One variable</option><option value="multiple">Multiline value</option><option value="bulk">Paste .env</option>
        </select></label>
        {mode!=="bulk"&&<label>Variable name<input aria-label="Variable name" maxLength={96} spellCheck={false} autoComplete="off" value={name} onChange={e=>setName(e.target.value)} placeholder={vm.id===6?"ANTHROPIC_API_KEY":"LOG_LEVEL"}/></label>}
        {mode==="single"?<label>Value<input type="password" autoComplete="new-password" value={value} onChange={e=>setValue(e.target.value)}/></label>:
        <label>{mode==="bulk"?"NAME=value per line":"Multiline value"}<textarea spellCheck={false} autoComplete="off" rows={5} value={value} onChange={e=>setValue(e.target.value)}/></label>}
        <small>{mode==="bulk"?"Comments and blank lines are skipped. Paste adds or replaces entries. Omitted entries stay in place. ":""}Values are literal. Login, connection and system settings are reserved. {vm.healthy?"Saving restarts only this VM.":"Changes apply at startup."}</small>
        {error&&<p role="alert">{error}</p>}
        <div className="actions"><Dialog.Close type="button" disabled={busy}>Cancel</Dialog.Close>
          <Button type="submit" className="primary" disabled={blocked||busy||!keys||(!name&&!removed.length&&mode!=="bulk")||(mode!=="bulk"&&!name&&!!value)}>{busy?"Saving…":vm.healthy?"Save and restart":"Save"}</Button>
        </div>
      </form>
    </Dialog.Popup></Dialog.Portal>
  </Dialog.Root>
}
function Management({data,blocked,submit}:{data:Snapshot;blocked:boolean;submit:(body:object)=>Promise<void>}){
  const [env,setEnv]=useState<VM|null>(null);
  const [settings,setSettings]=useState<"files"|"secrets"|null>(null);
  const [op,setOp]=useState<Op|null>(null);
  const [name,setName]=useState("");
  const [nightly,setNightly]=useState(true),[boot,setBoot]=useState(true);
  const [cap,setCap]=useState(192),[weight,setWeight]=useState(100),[restart,setRestart]=useState(true);
  const [selection,setSelection]=useState("");
  const [pending,setPending]=useState(false),[error,setError]=useState("");
  const enabled=!!data.network?.enabled;
  const linked=data.vms.filter(v=>v.id===3||v.id===4);
  const ready=linked.length===2&&linked.every(v=>v.policy?.packaged&&v.healthy);
  const releases=data.catalog??[];
  const pkg=releases.find(r=>r.profile==="zola"&&r.packaged);
  const history=(v:VM)=>(data.snapshots??[]).filter(s=>s.apps.includes(v.id));
  const date=(s:string)=>new Date(s).toLocaleString("en-IN",{timeZone:"Asia/Kolkata",day:"numeric",month:"short",year:"numeric",hour:"numeric",minute:"2-digit"})+" IST";
  const open=(action:Op)=>{
    setSelection(action.vm?history(action.vm)[0]?.id??"":"");
    const policy=action.kind==="configure"?action.vm?.policy:null;
    setCap(policy?.limit_mib??192);setWeight(policy?.weight??100);setRestart(policy?.restart??true);
    setName("");setNightly(policy?.backup??true);setBoot(policy?.autostart??true);setError("");setOp(action);
  };
  const send=async()=>{
    if(!op)return;
    const params=op.kind==="configure"?{id:op.vm!.id,backup:nightly,autostart:boot,restart,weight,limit_mib:cap}:op.kind==="archive"?{id:op.vm!.id,archived:!op.vm!.policy?.archived}:op.kind==="clone"?{id:op.vm!.id,name:name.trim(),backup:nightly,autostart:boot}:op.kind==="install"?{name:name.trim(),backup:nightly,autostart:boot}:
      op.vm?{id:op.vm.id,...(op.kind==="restore"?{snapshot:selection}:op.kind==="update"?{image:op.release?.image_sha256}:{})}:{};
    setPending(true);
    try{await submit({kind:op.kind,...params});setOp(null)}
    catch(e){setError((e as Error).message)}
    finally{setPending(false)}
  };
  const present=data.network;
  const review=op?.kind==="configure"?"The host cap covers the VM and its overhead. Priority sets CPU weight under contention. High priority also protects half the guest RAM from reclaim. Reducing the cap can interrupt a busy VM.":
    op?.kind==="archive"?op.vm?.policy?.archived?"Reattach the preserved disk. Start the site manually once you are ready.":"Stop this site and remove it from startup. Keep its disk, reserved slot and existing backup preference. You can restore it later.":
    op?.kind==="clone"?"The source site stops briefly while Trine copies its disk, then starts again. Your copy runs independently with the current Zola release.":
    op?.kind==="install" ? "A private Zola site will start in a new microVM. It has one CPU, a dedicated disk and no LAN or peer access.":
    op?.kind==="restore"?"Trine will check the saved disk and briefly stop only this app. Changes since the snapshot will be replaced. You can undo the latest restore.":
    op?.kind==="undo"?"Swap back to the disk saved before the last restore. This app will briefly stop.":
    op?.kind==="update"?"The app restarts with the selected runtime and its existing disk. Trine verifies the image and worker before stopping it and rolls back if startup fails.":
    op?.kind==="probe"?"Check the guest DNS response, authenticate over STARTTLS and confirm the reverse connection is denied. No email will be sent.":
    op?.kind==="disconnect"?"Close the connection, revoke the credential and remove it from Git. Git and local mail restart during this operation.":
    "Trine provisions a dedicated Forgejo credential in local mail. Git and local mail restart. The credential is kept out of the browser.";
  return <>
    {settings&&<Settings mode={settings} apps={data.vms.filter(v=>v.policy?.packaged&&!v.policy.archived&&v.app!=="Zola")} blocked={blocked} load={()=>api("settings")} submit={submit} close={()=>setSettings(null)}/>}
    {env&&<Environment vm={env} blocked={blocked} submit={submit} close={()=>setEnv(null)}/>}
    {data.working?<p className="status" role="status"><Activity/> Applying changes. Other controls are paused.</p>:
      data.task&&<div role="status" className={"task-note "+(data.task.phase==="failed"?"amber":"green")}><i/>{data.task.message}<small>{date(new Date(data.task.at*1000).toISOString())}</small></div>}
    <section className="auto app-panel">
      <div className="heading"><h2>Installed apps</h2>
        <Button className="shared-open" disabled={blocked} onClick={()=>setSettings("secrets")}><KeyRound/>Shared secrets</Button>
        <Button className="primary" disabled={blocked||!pkg||data.vms.length>=16} onClick={()=>open({kind:"install",release:pkg,label:"Install Zola"})}><Plus/>Install app</Button>
      </div>
      {data.vms.filter(v=>v.policy&&!v.policy.archived).map(v=>{
        const p=v.policy!;
        const other=releases.find(r=>r.profile===p.profile&&r.image_sha256!==p.image_sha256);
        const locked=blocked||!v.healthy||(enabled&&(v.id===3||v.id===4));
        const verb=p.packaged?"Roll back":"Update";
        return <div className="app-line" key={v.id}>
          <div className="app-name"><span>{v.app==="OpenCode"?<Terminal/>:v.app==="Zola"?<FileText/>:v.app==="Forgejo"?<GitBranch/>:v.app==="Miniflux"?<Rss/>:<Mail/>}</span>
          <div><strong>{v.name}</strong><small>{v.app} · {p.version} · VM {v.id}</small>{v.app==="OpenCode"&&<small>Isolated terminal · 2 GiB workspace disk · provider HTTPS</small>}{v.app==="Miniflux"&&<small>Native PostgreSQL · public HTTPS feeds · private web access</small>}<small>{history(v).length} recovery points{!v.healthy?" · Start to manage":""}</small></div></div>
          <div className="app-buttons">
            {v.app==="OpenCode"&&v.healthy&&<a className="site" href="http://127.0.0.1:14096/" target="_blank" rel="noopener noreferrer">Open workspace <ExternalLink size={15}/></a>}
            {v.app==="Miniflux"&&v.healthy&&<a className="site" href="http://127.0.0.1:18086/" target="_blank" rel="noopener noreferrer">Open reader <ExternalLink size={15}/></a>}
            {v.app==="OpenCode"&&<Button disabled={blocked} onClick={()=>setSettings("files")}><FileText/>Configuration files</Button>}
            {p.packaged&&v.app!=="Zola"&&<Button disabled={blocked} aria-label={"Environment "+v.name} onClick={()=>setEnv(v)}><KeyRound/>Environment</Button>}
            <Button disabled={blocked} aria-label={"Configure "+v.name} onClick={()=>open({kind:"configure",vm:v,label:"Configure"})}>Configure</Button>
            {v.app==="Zola"&&<Button disabled={locked||data.vms.length>=16} aria-label={"Clone "+v.name} onClick={()=>open({kind:"clone",vm:v,label:"Clone site",release:pkg})}>Clone</Button>}
            {v.id>5&&v.app==="Zola"&&<Button disabled={blocked} onClick={()=>open({kind:"archive",vm:v,label:"Remove and keep disk"})}>Remove</Button>}
            {other&&<Button disabled={locked} aria-label={verb+" "+v.name} onClick={()=>open({kind:"update",vm:v,label:verb,release:other})}><RotateCw/>{verb}</Button>}
            <Button disabled={locked||!history(v).length} aria-label={"Restore "+v.name} onClick={()=>open({kind:"restore",vm:v,label:"Restore disk"})}><HardDrive/>Restore</Button>
            {v.undo&&<Button disabled={locked} aria-label={"Undo restore "+v.name} onClick={()=>open({kind:"undo",vm:v,label:"Undo restore"})}>Undo</Button>}
          </div>
        </div>
      })}
      {data.vms.filter(v=>v.policy?.archived).map(v=><div key={v.id} className="app-line"><strong>{v.name} · saved disk</strong><Button disabled={blocked} onClick={()=>open({kind:"archive",vm:v,label:"Reattach site"})}>Reattach</Button></div>)}
      <div className="autofoot"><small>Release changes affect the app runtime. Restores replace a single data disk. {enabled?"Revoke the mail connection before changing either endpoint.":"Only catalog releases with pinned hashes are available."}</small></div>
    </section>
    <section className="auto app-panel">
      <div className="heading"><h2>App catalog</h2><small>Native · one VM per app</small></div>
      <div className="native-grid">
        {(["zola","forgejo","stalwart","miniflux","opencode"] as const).map((name,i)=>{
          const p=releases.find(x=>x.profile===name&&x.packaged);
          if(!p)return null;
          return <article key={name}>
            <strong>{["Zola","Forgejo","Stalwart","Miniflux","OpenCode"][i]}</strong>
            <small>{p.version} · {p.limit_mib} MiB cap · {p.disk_mib} MiB disk</small>
            <p>{["Static website. Private pages, no guest network.","Private Git. Optional authenticated mail submission.","Local mail. Receives only approved connections.","Feed reader with PostgreSQL. Public HTTPS via a filtered proxy.","Private coding workspace. Terminal access inside the VM. HTTPS to approved AI providers."][i]}</p>
            {name==="zola"?<Button disabled={blocked||data.vms.length>=16} onClick={()=>open({kind:"install",release:p,label:"Install Zola"})}>Install Zola</Button>:<small>Installed · dedicated slot</small>}
          </article>
        })}
      </div>
    </section>
    <section className="auto app-panel">
      <div className="heading"><h2>Private connections</h2><span className={"status "+(enabled&&present?.forward==="authenticated"?"green":"")}><i/>{enabled?"Enabled":"Disabled"}</span></div>
      <div className="topology" aria-label="One-way local mail submission">
        <strong><GitBranch/>Forgejo</strong>
        <span><small>SMTP · TCP 587</small><ArrowRight/><small>STARTTLS</small></span>
        <strong><Mail/>Stalwart</strong>
      </div>
      <div className="app-line">
        <div><strong>mail.trine.home.arpa</strong><small>Forward · {present?.forward??"untested"} &nbsp; Reverse · {present?.reverse??"untested"}</small>
          {present?.tested&&<small>Checked {date(new Date(present.tested*1000).toISOString())}</small>}</div>
        <div className="app-buttons">
        <Button disabled={blocked||!ready} onClick={()=>open({kind:"probe",label:"Test connection"})}>Test connection</Button>
        <Button className={enabled?"":"primary"} disabled={blocked||!ready} onClick={()=>open(enabled?{kind:"disconnect",label:"Revoke access"}:{kind:"connect",label:"Allow mail"})}>{enabled?"Revoke access":"Allow mail"}</Button></div>
      </div>
      <div className="app-line">
        <div><strong>Submission credential</strong><small>{enabled?"forgejo@trine.home.arpa · Generation "+present?.generation:"No active secret"}</small>
        <small>{ready?"Only Forgejo can request this credential.":"Start both apps with their updated runtime to manage access."}</small></div>
        <Button disabled={blocked||!ready||!enabled} onClick={()=>open({kind:"rotate",label:"Rotate secret"})}><KeyRound/>Rotate secret</Button>
      </div>
    </section>
    <Dialog.Root open={!!op} onOpenChange={v=>{if(!v&&!pending)setOp(null)}}>
      <Dialog.Portal><Dialog.Backdrop className="backdrop"/><Dialog.Popup className="dialog maintenance">
        {op&&<form onSubmit={e=>{e.preventDefault();void send()}}>
          <Dialog.Title>{op.label}{op.vm?" · "+op.vm.name:""}</Dialog.Title>
          <Dialog.Description>{review}</Dialog.Description>
          {op.release&&<div className="release"><strong>{op.release.profile} {op.release.version}</strong><small>{op.release.guest_mib} MiB guest · {op.vm?.policy?.limit_mib??op.release.limit_mib} MiB cap · {op.release.disk_mib} MiB disk</small><small>Read-only root · SHA-256 {op.release.image_sha256.slice(0,14)}…</small></div>}
          {op.kind==="configure"&&op.vm?.policy&&<>
            <label>Host cap in MiB<input type="number" required min={Math.max(op.vm.assigned+32,op.vm.id===5?448:op.vm.id===6?768:0)} max={1536} value={cap||""} onChange={e=>setCap(Number(e.target.value))}/></label>
            <label>Priority<select value={weight} onChange={e=>setWeight(Number(e.target.value))}><option value={25}>Background</option><option value={100}>Normal</option><option value={400}>High</option></select></label>
            <label className="tick"><input type="checkbox" checked={restart} onChange={e=>setRestart(e.target.checked)}/>Restart automatically</label>
          </>}
          {(op.kind==="install"||op.kind==="clone")&&<>
            <label>Site name<input maxLength={36} required value={name} onChange={e=>setName(e.target.value)} placeholder="Personal notes"/></label></>}
          {["install","configure","clone"].includes(op.kind)&&<>
            <label className="tick"><input type="checkbox" checked={boot} onChange={e=>setBoot(e.target.checked)}/>Start at boot</label>
            <label className="tick"><input type="checkbox" checked={nightly} onChange={e=>setNightly(e.target.checked)}/>Include in scheduled backups</label>
          </>}
          {op.kind==="restore"&&op.vm&&<label>Recovery point<select value={selection} onChange={e=>setSelection(e.target.value)} required>{history(op.vm).map(s=><option key={s.id} value={s.id}>{date(s.time)} · {s.id.slice(0,8)}</option>)}</select></label>}
          {error&&<p role="alert">{error}</p>}
          <div className="actions"><Dialog.Close disabled={pending}>Cancel</Dialog.Close>
          <Button className="primary" disabled={blocked||pending||((op.kind==="install"||op.kind==="clone")&&!name.trim())||(op.kind==="restore"&&!selection)} type="submit">{pending?"Submitting…":op.label}</Button></div>
        </form>}
      </Dialog.Popup></Dialog.Portal>
    </Dialog.Root>
  </>
}
function Autonomy({data, blocked, begin}:{data:Snapshot; blocked:boolean;begin:()=>void}){
  const {backup:b,schedule:s}=data;
  const app=data.vms.find(v=>v.id===b?.slot);
  const running=b?.phase==="running";
  const failed=b?.phase==="failed";
  const stamp=b?.last?new Date(b.last*1000).toLocaleString("en-IN",{timeZone:"Asia/Kolkata",day:"numeric",month:"short",hour:"numeric",minute:"2-digit"})+" IST":"No completed set";
  return <>
    <section className="auto">
      <div className="heading">
        <h2>Restic backups</h2>
        <span role="status" className={"status "+(failed?"amber":b?.last&&!running?"green":"")}><i/>{running?"Backing up":failed?"Failed":b?.last?"Verified":"Scheduled"}</span>
      </div>
      <div className="schedule">
        <div><small>Daily schedule</small><strong>{s.daily} IST</strong><small>Keep {s.keep} sets on Pi</small></div>
        <div><small>Last success</small><strong>{stamp}</strong><small>{b?.last ? (b.bytes!=null?(b.bytes/1048576).toFixed(1)+" MiB added · ":"")+b.sets+(b.sets===1?" snapshot":" snapshots"):"Waiting for first backup"}</small></div>
        <div><small>Minimum free space</small><strong>{(s.reserve_mib/1024).toFixed(1)} GiB</strong><small>Reserved after backup</small></div>
      </div>
      {running&&<p role="status" className="pad">{app?"Saving "+app.name:b?.count?"Verifying snapshot":"Preparing disks"} · {b?.count} of {b?.total??data.vms.length} complete</p>}
      {failed&&<p className="warning" role="alert">Backup failed{app?" during "+app.name:""}. Check the backup service journal on the Pi.</p>}
      <div className="autofoot"><small>Each app pauses briefly. Snapshots are on this Pi. The Mac holds a copy of the repository password.</small><Button className="primary" disabled={blocked||running||!data.vms.some(v=>v.policy?.backup)} onClick={begin}><HardDrive/>Back up now</Button></div>
    </section>
    <section className="auto">
      <div className="heading"><h2>App policies</h2><small>Manifest v1</small></div>
      {data.vms.map(v=><div key={v.id} className="policies">
        <div><strong>{v.name}</strong><small>{v.app} {v.policy?.version}</small></div>
        {v.policy ? <>
          <div><small>At boot</small>{v.paused?"Paused":v.policy.autostart?"Start":"Manual"}</div>
          <div><small>Recovery</small>{v.policy.restart?"Automatic":"Manual"}{v.restarts? " · "+v.restarts:""}</div>
          <div><small>RAM cap</small>{v.policy.limit_mib} MiB</div>
          <div><small>Disk</small>{v.policy.disk_mib} MiB</div>
          <div><small>Backup</small>{v.policy.backup?"Included":"Excluded"}</div>
        </>:<small>Manual VM · outside the manifest and scheduled backups</small>}
      </div>)}
      <div className="autofoot"><small>Automatic recovery allows four starts in three minutes. Stopping a managed app keeps it paused across boots until you choose Start.</small></div>
    </section>
  </>
}

function App() {
  const [data, setData] = useState<Snapshot | null>(null);
  const [points, setPoints] = useState<Point[]>([]);
  const [page, setPage] = useState(0);
  const [dark, setDark] = useState(localStorage.theme !== "light");
  const [auth, setAuth] = useState(false);
  const [stale, setStale] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState("");
  const [sheet, setSheet] = useState<Sheet | null>(null);
  const [logs, setLogs] = useState("");
  const [filter, setFilter] = useState("All");
  const [name, setName] = useState("");
  const [secret, setSecret] = useState("");
  const generation = useRef(0);
  const pending = useRef(false);
  const latest = points.at(-1);
  function disconnect() {
    generation.current++;
    pending.current = false;
    setData(null);
    setPoints([]);
    setAuth(true);
    setSheet(null);
    setLogs("");
    setError("");
    setSecret("");
  }
  async function refresh(force = false) {
    if (pending.current && !force) return;
    pending.current = true;
    const id = ++generation.current;
    try {
      const s = await api<Snapshot>("state");
      if (id !== generation.current) return;
      const time = Date.now();
      setData(s);
      setAuth(false);
      setStale(false);
      setPoints((history) => [
        ...history.filter((p) => time - p.time < 60000),
        { time, host: s.total - s.available, workers: totalPss(s.vms) },
      ]);
    } catch (e) {
      if (id !== generation.current) return;
      if (e instanceof AuthError) disconnect();
      else setStale(true);
    } finally {
      if (id === generation.current) pending.current = false;
    }
  }
  async function run(title: string, fn: () => Promise<unknown>) {
    setError("");
    setBusy(title);
    try {
      await fn();
      setSheet(null);
      setSecret("");
      await refresh(true);
    } catch (e) {
      if (e instanceof AuthError) disconnect();
      setError((e as Error).message);
    } finally {
      setBusy("");
    }
  }
  useEffect(() => {
    if (ticket) void run("Connecting", () => api("login", { ticket }));
    else void refresh();
  }, []);
  useEffect(() => {
    if (auth || busy) return;
    const t = setInterval(() => {
      if (!document.hidden) void refresh();
    }, 2000);
    const show = () => {
      if (!document.hidden) void refresh();
    };
    document.addEventListener("visibilitychange", show);
    return () => {
      clearInterval(t);
      document.removeEventListener("visibilitychange", show);
    };
  }, [auth, busy]);
  useEffect(() => {
    const t = setInterval(() => {
      if (latest && Date.now() - latest.time > 6500) setStale(true);
    }, 1000);
    return () => clearInterval(t);
  }, [latest]);
  useEffect(() => {
    document.documentElement.dataset.theme = dark ? "dark" : "light";
    localStorage.theme = dark ? "dark" : "light";
  }, [dark]);
  function operate(v: VM, action: string) {
    return run(action + " · " + v.name, () =>
      api("vms/" + v.id + "/" + action, {}),
    );
  }
  function showLogs(vm: VM) {
    setLogs("Reading journal…");
    setError("");
    setSheet({ kind: "logs", vm });
    api<{ text: string }>("vms/" + vm.id + "/logs")
      .then((r) => setLogs(r.text))
      .catch((e) => {
        if (e instanceof AuthError) disconnect();
        else setLogs(e.message);
      });
  }
  const notice = error && (
    <p role="alert" className="warning">
      <CircleAlert size={16} />
      {error}
    </p>
  );
  if (!data)
    return (
      <main className="login">
        <section>
          <div className="sky">
            <Mark />
          </div>
          <div className="pad">
            <h1>
              {auth
                ? "Connect to Whitefield"
                : stale
                  ? "Pi unavailable"
                  : "Connecting to Pi…"}
            </h1>
            {auth ? (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  void run("Connecting", () =>
                    api("login", { key: secret.trim() }),
                  );
                }}
              >
                <p>
                  Open <strong>Trine.command</strong> on your Mac to sign in, or
                  enter your Pi’s administrator key.
                </p>
                <label>
                  Administrator key
                  <input
                    autoFocus
                    autoComplete="current-password"
                    required
                    type="password"
                    value={secret}
                    onChange={(e) => setSecret(e.target.value)}
                  />
                </label>
                {notice}
                <Button type="submit" className="primary" disabled={!!busy}>
                  <KeyRound />
                  Sign in
                </Button>
              </form>
            ) : (
              stale && <p>Open Trine.command to reconnect the SSH tunnel.</p>
            )}
          </div>
        </section>
      </main>
    );
  const active = data.vms.filter(live),
    pss = totalPss(data.vms);
  const assigned = active.reduce((n, v) => n + v.assigned, 0);
  const used = data.total - data.available;
  const rows = data.vms.filter(
    (v) => !v.policy?.archived && (filter === "All" || (filter === "Running" ? live(v) : !live(v))),
  );
  const blocked = !!busy || stale || data.working || data.backup?.phase==="running";
  const newVM = (
    <Button
      className="primary"
      disabled={blocked || data.vms.length >= 16}
      onClick={() => {
        setName("");
        setError("");
        setSheet({ kind: "create" });
      }}
    >
      <Plus />
      Add microVM
    </Button>
  );
  const activity = (
    <section>
      <div className="heading">
        <h2>Recent activity</h2>
        {page !== 3 && (
          <Button className="link" onClick={() => setPage(3)}>
            View all <ArrowRight />
          </Button>
        )}
      </div>
      {data.events.length === 0 ? (
        <p className="pad">VM actions will appear here.</p>
      ) : (
        data.events.slice(0, page === 3 ? 40 : 3).map((ev, i) => (
          <div key={i} className="event">
            <span className={ev.result === "ok" ? "green" : "amber"}>
              {ev.result === "ok" ? <Check /> : <CircleAlert />}
            </span>
            <strong>{ev.name}</strong>
            <span>
              {ev.action} · {ev.result === "ok" ? "completed" : "failed"}
            </span>
            <time>{new Date(ev.at * 1000).toLocaleString()}</time>
          </div>
        ))
      )}
    </section>
  );
  return (
    <div className="shell">
      <aside>
        <Mark />
        <nav>
          {pages.map((p, i) => {
            const Icon = icons[i];
            return (
              <Button
                key={p}
                aria-current={page === i ? "page" : undefined}
                onClick={() => {
                  setPage(i);
                  setFilter("All");
                }}
              >
                <Icon />
                {p}
              </Button>
            );
          })}
        </nav>
        <div className="foot">
          <Cpu />
          <div>
            Raspberry Pi 4<small>ARM64 · libkrun</small>
          </div>
        </div>
      </aside>
      <main>
        <header>
          <div>
            Whitefield <ChevronRight />
            {pages[page]}
          </div>
          <span className={"status " + (stale ? "amber" : "green")}>
            <i />
            {stale ? "Stale" : busy ? "Updating" : "Live"}
          </span>
          <Button
            aria-label={dark ? "Light theme" : "Dark theme"}
            onClick={() => setDark(!dark)}
          >
            {dark ? <Sun /> : <Moon />}
          </Button>
          <Button
            aria-label="Sign out"
            disabled={!!busy}
            onClick={() =>
              void api("logout", {})
                .then(disconnect)
                .catch((e) => setError(e.message))
            }
          >
            <LogOut />
          </Button>
        </header>
        {stale && (
          <p role="alert" className="warning">
            Readings paused. Last update{" "}
            {latest && new Date(latest.time).toLocaleTimeString()}. Check your
            SSH tunnel.
          </p>
        )}
        {busy && <p role="status">Working on {busy}…</p>}
        {!sheet && notice}
        {page === 0 ? (
          <section className="sky hero">
            <div>
              <small>YOUR RASPBERRY PI</small>
              <h1>Whitefield</h1>
              <p>
                {active.length} of {data.vms.length} microVMs running{" "}
                {data.temp !== null
                  ? " · " + (data.temp / 1000).toFixed(1) + " °C"
                  : ""}
              </p>
            </div>
          </section>
        ) : (
          <div className="title">
            <h1>{pages[page]}</h1>
            {page === 1 && newVM}
          </div>
        )}
        {(page === 0 || page === 2) && (
          <div className="cards">
            <section>
              <h3>
                <MemoryStick />
                Pi memory <span>{((used / data.total) * 100).toFixed(0)}%</span>
              </h3>
              <b>{gib(used)}</b>
              <span> / {gib(data.total)}</span>
              <Chart points={points} workers={false} />
              <div className="caption">
                {gib(data.available)} available <span>Last 60s</span>
              </div>
            </section>
            <section>
              <h3>
                <Box />
                MicroVM memory <span>PSS</span>
              </h3>
              <b>{mib(pss)}</b>
              <span> in use</span>
              <Chart points={points} workers />
              <div className="caption">
                {assigned} MiB assigned to running VMs <span>Last 60s</span>
              </div>
            </section>
          </div>
        )}
        {page === 2 && (
          <section>
            <div className="heading">
              <h2>Memory limits</h2>
              <small>cgroup v2</small>
            </div>
            {active.length ? (
              active.map((vm) => <RamBudget key={vm.id} vm={vm} />)
            ) : (
              <p className="pad">
                Start a microVM to see its enforced memory limit.
              </p>
            )}
          </section>
        )}
        {page===2&&<>
          <Budget data={data}/>
          <section className="pad">
            <h2>Last 24 hours</h2>
            <p>Pi memory · highest sample per 10 minutes · {data.history.length} intervals recorded</p>
            <Chart points={data.history} workers={false} span={86400000}/>
            <p>Combined VM PSS · highest sample per 10 minutes</p>
            <Chart points={data.history} workers span={86400000}/>
          </section>
        </>}
        {page === 2 && (
          <section className="pad">
            <h2>How to read these numbers</h2>
            <p>
              Pi memory is total RAM minus Linux’s available memory. It already
              includes the workers. Each worker’s proportional set size (PSS)
              counts private pages plus its share of shared pages. Host kernel
              costs can fall outside PSS.
            </p>
            <p>
              Assigned memory is guest RAM. Linux charges the VM’s cgroup for
              memory including the worker, guest, file cache and kernel
              allocations. The limit applies to that charge. A worker can be
              stopped if Linux cannot reclaim enough memory. Peak covers the
              current cgroup lifetime.
            </p>
            <small>
              Samples every 2 seconds while visible. Gaps indicate missing
              samples.
            </small>
          </section>
        )}
        {page === 4 && <Mailbox disconnect={disconnect} />}
        {page === 6 && <Management data={data} blocked={blocked} submit={async payload=>{await api("manage",payload);await refresh(true)}}/>}
        {page !== 6 && data.working && <p role="status">App maintenance in progress. Follow it in Apps.</p>}
        {page === 5 && <Autonomy data={data} blocked={blocked} begin={()=>setSheet({kind:"backup"})}/>}
        {page === 0 && data.backup?.phase==="failed" && <p role="alert" className="warning">The last backup failed. Open Autonomy for details.</p>}
        {page !== 5 && data.backup?.phase==="running" && <p role="status">Backup in progress. VM controls will return when it finishes.</p>}
        {page < 3 && (
          <section>
            <div className="heading">
              <h2>
                {page === 2 ? "Worker memory" : "MicroVMs"}{" "}
                <small>{data.vms.length} / 16</small>
              </h2>
              {page === 0 ? (
                newVM
              ) : page === 1 ? (
                <select
                  aria-label="Filter microVMs"
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                >
                  {["All", "Running", "Stopped"].map((s) => (
                    <option key={s}>{s}</option>
                  ))}
                </select>
              ) : (
                <HardDrive />
              )}
            </div>
            <div className="row labels">
              <span>Name</span>
              <span>App health</span>
              <span>Actual PSS</span>
              <span>Assigned</span>
              <span>{page === 2 ? "Process ID" : "Controls"}</span>
            </div>
            {!rows.length && <p className="pad">No matching microVMs.</p>}
            {rows.map((v) => (
              <div className="row" key={v.id}>
                <div className="identity">
                  <span>
                    {v.app === "OpenCode" ? <Terminal/> : v.app === "Miniflux" ? <Rss/> : v.app === "Forgejo" ? (
                      <GitBranch />
                    ) : v.app === "Stalwart" ? (
                      <Mail />
                    ) : (
                      <FileText />
                    )}
                  </span>
                  <div>
                    {v.healthy && !stale && v.app === "Stalwart" ? (
                      <Button
                        className="mailopen site"
                        onClick={() => setPage(4)}
                      >
                        {v.name} <Mail />
                      </Button>
                    ) : v.healthy && !stale ? (
                      <a
                        className="site"
                        href={
                          v.app === "Forgejo"
                            ? "http://localhost:4181/"
                            : v.app === "OpenCode" ? "http://127.0.0.1:14096/"
                            : v.app === "Miniflux" ? "http://127.0.0.1:18086/"
                            : "/api/vms/" + v.id + "/site"
                        }
                        target="_blank"
                        rel="noopener noreferrer"
                        aria-label={"Open " + v.name + " in a new tab"}
                      >
                        <strong>{v.name}</strong>{" "}
                        <ExternalLink aria-hidden="true" />
                      </a>
                    ) : (
                      <strong>{v.name}</strong>
                    )}
                    <small>
                      {v.app} · VM {String(v.id).padStart(2, "0")}
                    </small>
                  </div>
                </div>
                <span
                  className={
                    "status " +
                    (v.healthy
                      ? "green"
                      : v.state === "inactive"
                        ? ""
                        : "amber")
                  }
                >
                  <i />
                  {label(v)}
                </span>
                <div>
                  <small className="mobile">Actual PSS</small>
                  {mib(v.pss)}
                </div>
                <div>
                  <small className="mobile">Assigned</small>
                  {v.assigned} MiB
                </div>
                {page === 2 ? (
                  <div className="controls">PID {v.pid || "—"}</div>
                ) : (
                  <div className="controls">
                    <Button
                      title="Logs"
                      aria-label={"Logs for " + v.name}
                      disabled={blocked}
                      onClick={() => showLogs(v)}
                    >
                      <Terminal />
                    </Button>
                    {live(v) ? (
                      <>
                        <Button
                          title="Restart"
                          aria-label={"Restart " + v.name}
                          disabled={blocked}
                          onClick={() => {
                            setError("");
                            setSheet({ kind: "restart", vm: v });
                          }}
                        >
                          <RotateCw />
                        </Button>
                        <Button
                          title="Stop"
                          aria-label={"Stop " + v.name}
                          disabled={blocked}
                          onClick={() => {
                            setError("");
                            setSheet({ kind: "stop", vm: v });
                          }}
                        >
                          <Square />
                        </Button>
                      </>
                    ) : (
                      <Button
                        className="link"
                        disabled={blocked}
                        aria-label={"Start " + v.name}
                        onClick={() => void operate(v, "start")}
                      >
                        <Play />
                        Start
                      </Button>
                    )}
                  </div>
                )}
              </div>
            ))}
          </section>
        )}
        {(page === 0 || page === 3) && activity}
        <footer>
          Private SSH connection · raspberrypi4.local{" "}
          <span>
            Updated {latest && new Date(latest.time).toLocaleTimeString()}
          </span>
        </footer>
      </main>
      <Dialog.Root
        open={!!sheet}
        onOpenChange={(open) => {
          if (!open && !busy) {
            setSheet(null);
            setError("");
          }
        }}
      >
        <Dialog.Portal>
          <Dialog.Backdrop className="backdrop" />
          <Dialog.Popup
            className={"dialog " + (sheet?.kind === "logs" ? "wide" : "")}
          >
            <Dialog.Close
              aria-label="Close"
              className="close"
              disabled={!!busy}
            >
              <X />
            </Dialog.Close>
            {sheet && (
              <>
                <Dialog.Title>
                  {sheet.kind === "backup" ? "Back up app disks?" : sheet.kind === "create"
                    ? "Add microVM"
                    : sheet.kind === "logs"
                      ? "Logs · " + sheet.vm.name
                      : (sheet.kind === "stop" ? "Stop " : "Restart ") +
                        sheet.vm.name +
                        "?"}
                </Dialog.Title>
                <Dialog.Description>
                  {sheet.kind === "backup" ? "Included apps will pause one at a time. Active apps restart after their disks are saved. Paused apps stay paused." : sheet.kind === "create"
                    ? "Reserve a slot for a Zola static site with 1 vCPU, 128 MiB of RAM and a private data disk. You can start it after creation. This VM starts manually and is excluded from scheduled backups until added to the manifest."
                    : sheet.kind === "logs"
                      ? "Latest 36 journal entries from this Pi boot."
                      : "This will interrupt service. The private data disk will be kept."}
                </Dialog.Description>
                {sheet.kind === "logs" ? (
                  <pre>{logs}</pre>
                ) : (
                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      if (sheet.kind === "backup") { void run("Starting backup",()=>api("backup",{})) } else if (sheet.kind === "create") {
                        void run("Adding microVM", async () => {
                          await api("vms", { name });
                          setFilter("All");
                        });
                      } else void operate(sheet.vm, sheet.kind);
                    }}
                  >
                    {sheet.kind === "create" && (
                      <label>
                        Name
                        <input
                          maxLength={36}
                          value={name}
                          onChange={(e) => setName(e.target.value)}
                          required
                          placeholder="e.g. Personal notes"
                        />
                      </label>
                    )}
                    {notice}
                    <div className="actions">
                      <Dialog.Close disabled={!!busy}>Cancel</Dialog.Close>
                      <Button
                        className="primary"
                        type="submit"
                        disabled={blocked}
                      >
                        {busy
                          ? "Working…"
                          : sheet.kind === "backup" ? "Start backup" : sheet.kind === "create"
                            ? "Add microVM"
                            : sheet.kind === "stop"
                              ? "Stop microVM"
                              : "Restart microVM"}
                      </Button>
                    </div>
                  </form>
                )}
              </>
            )}
          </Dialog.Popup>
        </Dialog.Portal>
      </Dialog.Root>
    </div>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
