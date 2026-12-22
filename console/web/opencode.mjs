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
  const oc=await context.newPage();
  await oc.route("**/*",r=>new URL(r.request().url()).origin===appOrigin?r.continue():r.abort());
  await oc.goto(appOrigin,{waitUntil:"domcontentloaded"});
  assert.match(await oc.title(),/OpenCode/i);
  assert.equal((await context.request.get(appOrigin+"/api/info")).status(),200);
  await oc.locator("button, input").first().waitFor({state:"attached"});
  console.log("OpenCode fields",await oc.locator("button,input").count());
  const body=await oc.locator("body").innerText();
  console.log("Private API and web UI passed. Body rendered",body.length,"characters.");
  const auth={Authorization:"Basic "+Buffer.from("opencode:"+password).toString("base64")};
  const sessionUrl=appOrigin+"/api/session";
  let trial;
  if(process.argv.includes("--exercise")){
    const created=await context.request.post(sessionUrl,{headers:auth,data:{title:"Trine persistence test "+crypto.randomUUID()}});
    if(!created.ok())throw Error("Test session creation failed HTTP "+created.status());
    const response=await created.json();
    const reply=response.data??response;
    trial=reply.id??reply.sessionID??reply.session?.id;
    if(!trial||!/^[a-zA-Z0-9_-]+$/.test(trial))throw Error("Unexpected session format "+Object.keys(reply).join(","));
    console.log("Created an empty session for the persistence check.");
  }
  await visit("apps");
  const path="../../opencode/verify/";
  await page.screenshot({path:path+"apps.png",fullPage:true});
  for(const id of [3,4,5,6]){
    await visit("apps/"+id+"/environment");
    await page.getByText("Saved variables").waitFor();
    await page.getByText("Loading names…").waitFor({state:"hidden"});
    assert.equal(await page.locator("main").getByRole("alert").count(),0);
    if(id===6){
      await page.screenshot({path:path+"environment.png"});
      await page.setViewportSize({width:390,height:844});
      await page.waitForTimeout(350);
      assert(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth+1));
      await page.screenshot({path:path+"mobile-env.png"});
      await page.setViewportSize({width:1360,height:990});
    }
  }
  const names=async(id)=>{const res=await page.request.get(origin+"/api/vms/"+id+"/environment",{headers:session});assert(res.ok());return await res.json()};
  const keyName="TRIAL_"+Date.now();
  if(process.argv.includes("--exercise")){
    const bad=await page.request.post(origin+"/api/manage",{headers:change,data:{kind:"environment",id:6,set:{OPENCODE_PASSWORD:"forbidden"},remove:[]}});
    assert.equal(bad.status(),400);
    const before=await names(6);
    const other=await names(5);
    const secret=crypto.randomUUID();
    const waitForJob=async(old)=>{
      for(let i=0;i<90;i++){
        await page.waitForTimeout(900);
        const s=await state();
        if(s.working)continue;
        const row=s.vms.find(r=>r.id===6);
        if(row.pid===old||!row.healthy)continue;
        assert.equal(s.task.phase,"complete");
        assert(s.vms.filter(r=>r.id!==6).every(r=>r.pid===snap.vms.find(v=>v.id===r.id).pid&&r.healthy));
        assert(!JSON.stringify(s).includes(secret));
        return row.pid;
      }
      throw Error("OpenCode did not return healthy after environment change");
    };
    const save=async()=>{
      const resp=page.waitForResponse(res=>res.url()===origin+"/api/manage");
      await button("Save and restart").click();
      const r=await resp;
      if(!r.ok())throw Error("Change rejected: HTTP "+r.status());
    };
    await visit("apps/6/environment");
    await button("Paste .env").click();
    await page.locator("textarea").fill("# literal test\n"+keyName+"="+secret+"=x$\n"+keyName+"_TWO='one two'");
    await save();
    const next=await waitForJob(vm.pid);
    let after=await names(6);
    assert.deepEqual(Object.keys(after),["names"]);
    assert(after.names.includes(keyName)&&after.names.includes(keyName+"_TWO"));
    assert.deepEqual(await names(5),other);
    assert(!JSON.stringify(after).includes(secret));
    console.log("Bulk add, reserved key rejection, hidden values and VM separation verified.");
    await visit("apps/6/environment");
    await button("Remove "+keyName).click();
    await button("Remove "+keyName+"_TWO").click();
    await save();
    await waitForJob(next);
    assert.deepEqual(await names(6),before);
    console.log("Removed both synthetic variables. Only OpenCode restarted.");
    const session=sessionUrl+"/"+trial;
    assert((await context.request.get(session,{headers:auth})).ok());
    assert((await context.request.delete(session,{headers:auth})).ok());
    console.log("Session survived both restarts and the test session was deleted.");
  }
  if(process.argv.includes("--backup")){
    assert(snap.snapshots.some(s=>s.controller&&ids.every(id=>s.apps.includes(id))));
    console.log("The dashboard lists a complete controller and six-app snapshot.");
  }
  await context.close();
  assert.deepEqual(errors,[]);
  console.log("Environment screens, desktop and mobile passed.");
} finally { await browser.close(); }
