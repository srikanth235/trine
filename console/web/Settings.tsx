import { useEffect, useState } from "react";
import { Dialog } from "@base-ui/react/dialog";
import { Button } from "@base-ui/react/button";
import { FileText, KeyRound, Plus, X } from "lucide-react";

type App = { id:number; name:string; state:string };
type Secret = {name:string; grants:Record<number,string>};
type Saved = {revision:number; files:Record<string,string>; secrets:Secret[]};
type Props = {
  mode:"files"|"secrets"; apps:App[]; blocked:boolean; close:()=>void;
  load:()=>Promise<Saved>; submit:(job:object)=>Promise<void>;
};
type Action = "create"|"grant"|"rotate"|"delete"|"revoke";
const example = JSON.stringify({share:"disabled",snapshots:true},null,2);
const filename = "opencode.json";

function restartNote(ids:number[], apps:App[]) {
  const live=apps.filter(a=>ids.includes(a.id)&&a.state==="active").map(a=>a.name);
  const later=apps.filter(a=>ids.includes(a.id)&&a.state!=="active").map(a=>a.name);
  return [live.length?"Restarts "+live.join(", ")+".":"",later.length?"Applies at next start for "+later.join(", ")+".":""].join(" ");
}
export function Settings({mode,apps,blocked,load,close,submit}:Props) {
  const [data,setData]=useState<Saved>();
  const [error,setError]=useState("");
  const [saving,setSaving]=useState(false);
  const [path,setPath]=useState(filename);
  const [body,setBody]=useState("");
  const [command,setCommand]=useState("");
  const [deleting,setDeleting]=useState(false);
  const [action,setAction]=useState<Action>();
  const [selected,setSelected]=useState<Secret>();
  const [name,setName]=useState("");
  const [value,setValue]=useState("");
  const [variable,setVariable]=useState("");
  const [id,setId]=useState(6);
  useEffect(()=>{
    let active=true;
    load().then(s=>{
      if(!active)return;
      setData(s);setBody(s.files[filename]??"");
    }).catch(()=>{if(active)setError("Unable to load settings. Reopen this panel to retry.")});
    return ()=>{active=false};
  },[]);
  const choose=(op?:Action,secret?:Secret,target?:number)=>{
    setAction(op);setSelected(secret);setError("");setValue("");setName("");setVariable("");
    setId(target??[6,3,4,5].find(i=>apps.some(a=>a.id===i)&&!secret?.grants[i])??0);
  };
  const busy=blocked||saving;
  const changed=data&&body!==(data.files[path]??"");
  const existing=!!data?.files[path];
  const label=(i:number)=>apps.find(a=>a.id===i)?.name??"VM "+i;
  const save=async(edit:object)=>{
    if(!data||busy)return;
    setSaving(true);
    try{
      await submit({kind:"settings",revision:data.revision,edit});
      setValue("");close();
    }catch(e){setError((e as Error).message);setSaving(false)}
  };
  const fileEdit=()=>{
    if(deleting)return save({op:"delete_file",path});
    if(!path&&!/^[a-zA-Z0-9][a-zA-Z0-9_-]{0,47}$/.test(command)){
      setError("Start with a letter or number. Use up to 48 letters, digits, underscores or dashes.");return;
    }
    if(!path&&["init","goal","review","automation"].includes(command.toLowerCase())){
      setError("That command is built into OpenCode. Choose another name.");return
    }
    const file=path||"commands/"+command+".md";
    if(!path&&data?.files[file]){setError("That command exists. Select its file to edit it.");return}
    if(file===filename){
      try{JSON.parse(body)}catch{setError("Check JSON syntax. Remove comments and trailing commas.");return}
    }
    return save({op:"save_file",path:file,body});
  };
  const secretEdit=()=>{
    if(action==="create")return save({op:action,name,value});
    if(!selected||!action)return;
    const edit={op:action,name:selected.name};
    if(action==="rotate")return save({...edit,value});
    if(action==="grant")return save({...edit,id,variable});
    if(action==="revoke")return save({...edit,id});
    return save(edit);
  };
  const files=mode==="files";
  const affected=selected&&action==="rotate"?Object.keys(selected.grants).map(Number):action==="grant"||action==="revoke"?[id]:[];
  const titles={create:"Create secret",grant:"Grant access",rotate:"Rotate secret",delete:"Delete secret",revoke:"Revoke access"};
  const note=restartNote(files?[6]:affected,apps);
  return <Dialog.Root open onOpenChange={v=>{if(!v&&!saving)close()}}>
    <Dialog.Portal><Dialog.Backdrop className="backdrop"/>
      <Dialog.Popup className="dialog maintenance env-editor settings-panel">
        <Dialog.Close aria-label="Close settings" className="close" disabled={saving}><X/></Dialog.Close>
        <Dialog.Title>{files?"Configuration files · OpenCode":"Shared secrets"}</Dialog.Title>
        <Dialog.Description>{files?"Manage files under /etc/opencode. The workspace stays separate.":"Store a value once. Each app needs an explicit grant to receive it."}</Dialog.Description>
        {error&&<p role="alert" className="amber">{error}</p>}
        {!data&&!error&&<p role="status">Loading settings…</p>}
        {data&&files&&<form onSubmit={e=>{e.preventDefault();void fileEdit()}}>
          <label>File<select aria-label="File" value={path} disabled={saving||changed||deleting} onChange={e=>{
            setPath(e.target.value);setCommand("");setBody(data.files[e.target.value]??"");setError("");
          }}>
            <option value={filename}>{filename}{data.files[filename]?"":" · new"}</option>
            {Object.keys(data.files).filter(p=>p!==filename).map(p=><option key={p}>{p}</option>)}
            <option value="">+ New command</option>
          </select></label>
          {!path&&<label>Command name<input autoComplete="off" placeholder="check-tests" maxLength={48} value={command} onChange={e=>setCommand(e.target.value)}/></label>}
          {deleting?<p>Remove <code>{path}</code> from OpenCode? This discards the Trine copy.</p>:<>
            <div className="settings-bar">
              <strong><FileText/>{path===filename?"JSON":"Markdown"}</strong>
              {path===filename&&!body&&!existing&&<Button type="button" onClick={()=>setBody(example)}>Use example</Button>}
              <small>{new TextEncoder().encode(body).length.toLocaleString()} / 16,384 bytes</small>
            </div>
            <textarea aria-label="File contents" autoComplete="off" rows={9} spellCheck={false} placeholder={path===filename?example:"Describe the task for this command. Use $ARGUMENTS for input."} value={body} onChange={e=>{setBody(e.target.value);setError("")}}/>
            {path===filename&&<details><summary>Supported settings</summary><small>Use model (provider/model), default_agent, username, timezone, snapshots, automations, share (disabled or manual), update (disable), compaction (auto, background or prune), or $schema. Use strict JSON without comments.</small></details>}
            {path!==filename&&<small>Use <code>/{path?path.slice(9,-3):command||"check-tests"}</code> in OpenCode after the restart. Reopen the workspace if the menu is stale.</small>}
            <small>Files are readable in this portal. Keep credentials in Shared secrets.</small>
          </>}
          <p className="settings-note">{note}</p>
          <div className="actions">
            {existing&&!deleting&&<Button type="button" className="danger" disabled={busy||changed} onClick={()=>setDeleting(true)}>Remove file</Button>}
            {changed&&<Button type="button" disabled={saving} onClick={()=>{setBody(data.files[path]??"");setError("")}}>Discard edits</Button>}
            <Button type="button" disabled={saving} onClick={()=>deleting?setDeleting(false):close()}>Cancel</Button>
            <Button type="submit" className="primary" disabled={busy||(!deleting&&(!changed||!body.trim()||(!path&&!command)))}>{deleting?"Confirm removal":apps.find(a=>a.id===6)?.state==="active"?"Save and restart":"Save file"}</Button>
          </div>
        </form>}
        {data&&!files&&!action&&<>
          {!data.secrets.length&&<div className="secret-empty"><KeyRound/><strong>No shared secrets</strong><small>New secrets start with no app access.</small></div>}
          {data.secrets.map(s=><div className="secret-card" key={s.name}>
            <div className="settings-bar"><strong><KeyRound/>{s.name}</strong><small>{Object.keys(s.grants).length} of {apps.length} apps</small></div>
            {Object.entries(s.grants).map(([i,key])=><div className="settings-bar grant" key={i}>
              <span>{label(+i)} · <code>{key}</code></span>
              <Button aria-label={"Revoke "+s.name+" from "+label(+i)} onClick={()=>choose("revoke",s,+i)}>Revoke</Button>
            </div>)}
            <div className="secret-actions">
              <Button disabled={apps.every(a=>!!s.grants[a.id])} aria-label={"Grant "+s.name} onClick={()=>choose("grant",s)}>Grant access</Button>
              <Button aria-label={"Rotate "+s.name} onClick={()=>choose("rotate",s)}>Rotate</Button>
              {!Object.keys(s.grants).length&&<Button className="danger" aria-label={"Delete "+s.name} onClick={()=>choose("delete",s)}>Delete</Button>}
            </div>
          </div>)}
          <div className="actions"><Dialog.Close>Done</Dialog.Close><Button className="primary" disabled={busy} onClick={()=>choose("create")}><Plus/>New secret</Button></div>
        </>}
        {data&&!files&&action&&<form autoComplete="off" onSubmit={e=>{e.preventDefault();void secretEdit()}}>
          <h3>{titles[action]}{selected?" · "+selected.name:""}</h3>
          {action==="create"&&<label>Secret name<input required maxLength={48} placeholder="model-key" value={name} onChange={e=>setName(e.target.value)}/></label>}
          {(action==="create"||action==="rotate")&&<>
            <label>Secret value<input required type="password" autoComplete="new-password" value={value} onChange={e=>setValue(e.target.value)}/></label>
            <small>Saved values stay hidden. Trine encrypts them on the Pi and in backups. Apps with access can read their values.</small>
            {action==="create"&&<p>After saving, reopen Shared secrets and choose Grant access.</p>}
            {action==="rotate"&&<p>Replace the value for every granted app. Revoke the old key at the provider after verification.</p>}
          </>}
          {action==="grant"&&<><label>App<select aria-label="App" value={id} onChange={e=>setId(Number(e.target.value))}>
            {apps.filter(a=>!selected?.grants[a.id]).map(a=><option key={a.id} value={a.id}>{a.name}</option>)}
          </select></label>
          <label>Environment variable<input required maxLength={96} autoComplete="off" spellCheck={false} placeholder="ANTHROPIC_API_KEY" value={variable} onChange={e=>setVariable(e.target.value)}/></label>
          <small>Code running in {label(id)} can read this value. Grant access only to trusted apps.</small></>}
          {action==="revoke"&&<p>Remove <code>{selected?.grants[id]}</code> from {label(id)}? Copies the app has already saved may remain.</p>}
          {action==="delete"&&<p>This permanently removes the saved value from the live store. Older backups may retain it.</p>}
          {note&&<p className="settings-note">{note}</p>}
          <div className="actions"><Button type="button" disabled={saving} onClick={()=>choose()}>Back</Button><Button className="primary" type="submit" disabled={busy}>{saving?"Saving…":titles[action]}</Button></div>
        </form>}
      </Dialog.Popup>
    </Dialog.Portal>
  </Dialog.Root>;
}
