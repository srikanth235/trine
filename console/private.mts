import {createServer} from "node:https";
import {request, type ServerResponse} from "node:http";
import {readFileSync} from "node:fs";
import {execFile} from "node:child_process";
import {homedir} from "node:os";
import type {TLSSocket} from "node:tls";

const dir=homedir()+"/.config/trine/routes/";
const port=18443;
const routes=new Map([["reader.trine.localhost",18086],["git.trine.localhost",4181]]);
const close=(res:ServerResponse,status:number)=>{
  if(!res.headersSent)res.writeHead(status,{"cache-control":"no-store"});
  res.end();
};
let running=0;
const server=createServer({key:readFileSync(dir+"service.key"),cert:readFileSync(dir+"service.pem"),minVersion:"TLSv1.2",requestTimeout:30000,headersTimeout:8000},(req,res)=>{
  const host=(req.socket as TLSSocket & {servername?:string}).servername??"";
  const path=req.url??"";
  if(req.headers.host!==host+":"+port||!/^\/(?!\/)/.test(path)||path.includes("\\"))return close(res,421);
  if(req.headers.origin&&req.headers.origin!=="https://"+req.headers.host)return close(res,403);
  if(req.headers["sec-fetch-site"]==="cross-site"&&req.method!=="GET")return close(res,403);
  const site=/^site-([12]|[7-9]|1[0-6])\.trine\.localhost$/.exec(host);
  if(site){
    if(path!=="/"||req.method!=="GET")return close(res,404);
    if(running>=3)return close(res,503);
    running++;
    execFile("/bin/bash",[new URL("route-site.sh",import.meta.url).pathname,site[1]],{timeout:14000,maxBuffer:32768},(err,body)=>{
      running--;
      if(err||!body)return close(res,502);
      res.writeHead(200,{"content-type":"text/html; charset=utf-8","content-security-policy":"sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'","x-content-type-options":"nosniff","cache-control":"no-store"});
      res.end(body);
    });
    return;
  }
  const upstream=routes.get(host);
  if(!upstream)return close(res,421);
  const headers={...req.headers};
  for(const key of Object.keys(headers))if(/^(connection|upgrade|te|trailer|transfer-encoding|proxy-.*|forwarded|x-forwarded-.*|keep-alive|x-real-ip|x-remote-.*|x-original-.*)$/i.test(key))delete headers[key];
  headers["x-forwarded-proto"]="https";
  headers["x-forwarded-host"]=req.headers.host;
  const out=request({hostname:"127.0.0.1",port:upstream,method:req.method,path,headers,agent:false,timeout:25000},reply=>{
    const h=reply.headers;
    delete h.connection;
    delete h["transfer-encoding"];
    if(h.location){
      const base="http://127.0.0.1:"+upstream+"/";
      if(h.location.startsWith(base))h.location="/"+h.location.slice(base.length);
    }
    res.writeHead(reply.statusCode??502,h);
    reply.on("error",()=>res.destroy()).pipe(res);
  });
  out.on("timeout",()=>out.destroy()).on("error",()=>close(res,502));
  res.on("close",()=>out.destroy());
  req.pipe(out);
});
server.maxConnections=48;
server.listen(port,"127.0.0.1");
