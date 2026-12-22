import { chromium } from "playwright";
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";
const origin = "http://127.0.0.1:4176";
const browser = await chromium.launch();
try {
  const page = await browser.newPage({
    viewport: { width: 1360, height: 990 },
  });
  page.setDefaultTimeout(9000);
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("request", (r) => {
    if (new URL(r.url()).origin !== origin && new URL(r.url()).origin!=="http://127.0.0.1:18086") errors.push("external request");
  });
  const button = (name) => page.getByRole("button", { name, exact: true });
  const key = execFileSync(
    "ssh",
    [
      "-o",
      "BatchMode=yes","-o","ConnectTimeout=12","-S",process.env.HOME+"/.ssh/trine-4176.sock",
      "-o",
      "StrictHostKeyChecking=yes",
      "pi@raspberrypi4.local",
      "cat /etc/trine/key",
    ],
    { encoding: "utf8" },
  ).trim();
  const response = await page.request.post(origin + "/api/ticket", {
    headers: { Origin: origin, "X-Trine": "1" },
    data: { key },
  });
  assert(response.ok());
  const { ticket } = await response.json();
  await page.goto(origin + "/#" + ticket).catch(() => {
    throw Error("Failed to load console");
  });
  await page.getByText("Healthy", { exact: true }).nth(3).waitFor();
  assert.equal(page.url(), origin + "/");
  const session={"X-Trine-Session":await page.evaluate(()=>localStorage.getItem("trine-session"))};
  const change={...session,Origin:origin,"X-Trine":"1"};
  const visit=async hash=>{
    await page.goto(origin+"/#/"+hash);
    await page.locator("main h1").first().waitFor();
  };

  const state=async()=>await (await page.request.get(origin+"/api/state",{headers:session})).json();
  let snap=await state();
  const ids=snap.vms.map(v=>v.id);
  assert.deepEqual(ids,[1,2,3,4,5,6]);
  assert(snap.vms.every(v=>v.healthy));
  const vm=snap.vms.find(v=>v.id===6);
  assert(vm.policy.backup&&vm.policy.autostart&&vm.policy.restart&&vm.app==="OpenCode");
  console.log("Healthy",snap.vms.map(v=>[v.app,v.pid,v.pss].join(" ")).join(", "));
  const link=page.getByRole("link",{name:"Open OpenCode in a new tab"});
  assert.equal(await link.getAttribute("href"),"http://127.0.0.1:14096/");
  const appOrigin="http://127.0.0.1:14096";
  assert.equal((await page.request.get(appOrigin+"/api/info")).status(),401);
  const password=execFileSync("ssh",["-S",process.env.HOME+"/.ssh/trine-4176.sock","-o","StrictHostKeyChecking=yes","-o","BatchMode=yes","pi@raspberrypi4.local","~/.local/bin/trine-accounts opencode"],{encoding:"utf8"}).trim();
  const context=await browser.newContext({httpCredentials:{username:"opencode",password,origin:appOrigin}});

  const auth={Authorization:"Basic "+Buffer.from("opencode:"+password).toString("base64")};
  const service=async(path,method="GET",data)=>{
    const r=await context.request.fetch(appOrigin+"/api/"+path,{method,headers:auth,data});
    if(!r.ok())throw Error("OpenCode "+path+" returned HTTP "+r.status());
    if(!await r.text())return null;
    const json=await r.json();
    return json.data??json;
  };
  const portal=async()=>{
    const reply=await page.request.get(origin+"/api/settings",{headers:session});
    assert.equal(reply.status(),200);
    return reply.json();
  };
  const anonymous=await browser.newContext();
  assert.equal((await anonymous.request.get(origin+"/api/settings")).status(),401);
  await anonymous.close();
  const first=await portal();
  console.log("Settings require login. File count",Object.keys(first.files).length,"secret count",first.secrets.length);
  console.log("Eligible VM profiles",snap.vms.filter(v=>v.policy?.packaged&&v.app!=="Zola").map(v=>v.id));
  const config=await service("config");
  const commands=await service("command");
  console.log("OpenCode config and commands reachable",typeof config,Array.isArray(commands));
  const modal=page.getByRole("dialog");
  const main=page.locator("main");
  const files=async()=>{
    await visit("apps/6/files");
    await page.getByLabel("File contents",{exact:true}).waitFor();
    assert.equal(await main.getByRole("alert").count(),0);
  };
  const secrets=async()=>{
    await visit("access");
    await page.getByText("Loading secrets…").waitFor({state:"hidden"});
    assert.equal(await main.getByRole("alert").count(),0);
  };
  const path="../../secure/verify/";
  await files();
  if(!Object.keys(first.files).length){
    await button("Use example").click();
    await page.screenshot({path:path+"files.png"});
    await button("Discard edits").click();
  }
  await secrets();
  await button("New secret").click();
  await page.setViewportSize({width:390,height:844});
  assert(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth+1));
  await page.screenshot({path:path+"new-secret.png"});
  await page.setViewportSize({width:1360,height:990});
  await button("Cancel").click();
  console.log("Desktop and mobile settings screens passed");
  if(process.argv.includes("--exercise")){
    assert.equal(Object.keys(first.files).length,0,"An existing file is managed, skipping live file writes");
    const name="review"+crypto.randomUUID().slice(0,8);
    const variable="CHECK_"+Date.now();
    const marker="test-"+Date.now();
    const file="commands/"+name+".md";
    const content=JSON.stringify({username:marker,share:"disabled"});
    const prompt="Review the following without making changes. $ARGUMENTS";
    const revised="Check the tests for $ARGUMENTS. Do not edit files.";
    const one=crypto.randomUUID(),two=one+crypto.randomUUID();
    const request=async data=>page.request.post(origin+"/api/manage",{headers:change,data});
    const wait=async(previous,targets)=>{
      for(let i=0;i<100;i++){
        await page.waitForTimeout(800);
        const s=await state();
        if(s.working)continue;
        assert.equal(s.task.phase,"complete");
        if(s.vms.some(x=>!x.healthy))continue;
        for(const x of s.vms)assert.equal(x.pid!==snap.vms.find(v=>v.id===x.id).pid,targets.includes(x.id),"Unexpected PID change in VM "+x.id);
        const cfg=await portal();
        assert.equal(cfg.revision,previous+1);
        for(const value of [one,two])assert(!JSON.stringify([s,cfg]).includes(value));
        snap=s;
        return;
      }
      throw Error("Not all VMs recovered");
    };
    const commit=async(label,targets)=>{
      const previous=(await portal()).revision;
      const response=page.waitForResponse(r=>r.url()===origin+"/api/manage");
      const scope=await modal.count()?modal:main;
      await scope.locator("button[type=submit]").click();
      const r=await response;
      assert(r.ok(),"Portal rejected "+label+" HTTP "+r.status());
      await modal.waitFor({state:"hidden"});
      await wait(previous,targets);
      console.log(label,"passed. Restarted VMs",targets.join(",")||"none");
    };
    const remove=async p=>{
      await files();
      await main.locator(".file-list button").filter({hasText:p}).click();
      await button("Remove file").click();
      await commit("Confirm removal",[6]);
    };
    const denied=async(edit,revision)=>{
      const r=await request({kind:"settings",revision:revision??(await portal()).revision,edit});
      assert([400,409,502].includes(r.status()),"Expected refusal");
    };
    const grant=async(id,key)=>{
      await secrets();
      await button("Grant "+name).click();
      await modal.getByRole("combobox").selectOption(String(id));
      await page.getByLabel("Environment variable",{exact:true}).fill(key);
      await commit("Grant access",[id]);
    };
    const revoke=async i=>{
      await secrets();
      await button("Revoke "+name+" from "+snap.vms.find(v=>v.id===i).name).click();
      await commit("Revoke access",[i]);
    };
    const post=async (edit,ids)=>{
      const previous=(await portal()).revision;
      const reply=await request({kind:"settings",revision:previous,edit});
      assert(reply.ok());await wait(previous,ids);
    };
    const field=page.getByLabel("File contents",{exact:true});
    const matches=(obj,s)=>JSON.stringify(obj).includes(s);
    const shell=async len=>{
      const result=await service("pty","POST",{command:"/bin/bash",args:["-c","test \""+"$"+"{#"+variable+"}\" -eq "+len],title:"Trine test"});
      const id=result.id??result.pty?.id;
      assert(id&&/^[\w-]+$/.test(id),"Check PTY response fields "+Object.keys(result).join(","));
      try{
        for(let i=0;i<25;i++){
          const p=await service("pty/"+id);
          if(p.status==="exited"||p.exitCode!=null){
            assert.equal(p.exitCode,0,"Synthetic binding check failed or exit status unavailable. PTY fields "+Object.keys(p).join(","));
            console.log("OpenCode terminal verified synthetic variable",len?"present, length "+len:"absent");
            return;
          }
          await page.waitForTimeout(200);
        }
        throw Error("PTY state unavailable");
      }finally{
        const r=await context.request.delete(appOrigin+"/api/pty/"+id,{headers:auth});
        assert(r.ok()||r.status()===404);
      }
    };
    try{
      await denied({op:"save_file",path:"commands/review.md",body:"Check"});
      await denied({op:"save_file",path:"commands/../x.md",body:"test"});
      await denied({op:"save_file",path:"opencode.json",body:'{"server":{}}'});
      await denied({op:"grant",name,id:6,variable:"OPENCODE_PASSWORD"});
      if(!process.argv.includes("--secrets-only")){
      await files();
      await field.fill("{");
      await main.locator("button[type=submit]").click();
      await main.getByRole("alert").waitFor();
      await field.fill(content);
      await commit("Save and restart",[6]);
      assert(matches(await service("config"),marker),"OpenCode did not load managed JSON");
      console.log("OpenCode API confirmed the managed JSON value");
      await denied({op:"delete_file",path:"opencode.json"},first.revision);
      await files();
      await button("New command").click();
      await page.getByLabel("Command name").fill(name);
      await field.fill(prompt);
      await commit("Save and restart",[6]);
      const listed=async()=> (await service("command?location%5Bdirectory%5D=%2Fdata%2Fworkspace")).filter(c=>c.name===name);
      const check=async expected=>{
        assert.equal((await listed()).length,1,"Managed slash command unavailable at readiness");
        const effective=await service("config");
        assert(matches(effective,name)&&matches(effective,expected),"Missing command template");
        console.log("OpenCode returned the custom command once with the expected template");
      };
      await check(prompt);
      await files();
      await main.locator(".file-list button").filter({hasText:file}).click();
      await field.fill(revised);
      await commit("Save and restart",[6]);
      await check(revised);
      await remove(file);
      await remove("opencode.json");
      for(let i=0;i<40;i++){
        const active=(await service("plugin")).some(p=>p.id==="opencode.config.command"&&p.state.status==="active");
        if(active)break;
        if(i===39)throw Error("OpenCode command plugin failed to load");
        await page.waitForTimeout(500);
      }
      assert.equal((await listed()).length,0);
      const cleaned=await service("config");
      assert(!matches(cleaned,marker)&&!matches(cleaned,name));
      console.log("Verified both removals in OpenCode");
      }
      await secrets();
      await button("New secret").click();
      await page.getByLabel("Secret name").fill(name);
      await page.getByLabel("Secret value").fill(one);
      await commit("Create secret",[]);
      await grant(6,variable);
      await denied({op:"delete",name});
      const conflict=await request({kind:"environment",id:6,set:{[variable]:"unrelated"},remove:[]});
      assert(!conflict.ok());
      console.log("Live delete guard and variable conflict checks passed");
      if(!process.argv.includes("--no-shell"))await shell(one.length);
      await grant(5,variable+"_ALT");
      await secrets();
      if(first.secrets.length===0)await page.screenshot({path:path+"grants.png"});
      await button("Rotate "+name).click();
      await page.getByLabel("Secret value").fill(two);
      await commit("Rotate secret",[5,6]);
      if(!process.argv.includes("--no-shell"))await shell(two.length);
      await revoke(5);
      await revoke(6);
      if(!process.argv.includes("--no-shell"))await shell(0);
      await secrets();
      await button("Delete "+name).click();
      await commit("Delete secret",[]);
    }finally{
      for(let i=0;i<60&&(await state()).working;i++)await page.waitForTimeout(1000);
      snap=await state();
      const current=await portal();
      for(const [p,b] of [[file,prompt],[file,revised],["opencode.json",content]])if(current.files[p]===b)await post({op:"delete_file",path:p},[6]);
      const mine=current.secrets.find(s=>s.name===name);
      if(mine){
        for(const target of Object.keys(mine.grants))await post({op:"revoke",name,id:+target},[+target]);
        await post({op:"delete",name},[]);
      }
      const clean=await portal();
      assert(!clean.secrets.some(s=>s.name===name)&&clean.files[file]===undefined&&clean.files["opencode.json"]!==content);
      console.log("Test settings removed. All six VMs healthy.");
    }
  }
  assert.deepEqual(errors,[]);
  await context.close();
} finally {await browser.close()}
