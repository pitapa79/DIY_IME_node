// Optional joint development test for the experimental text.zenzai-convert Node (#140) with the
// Main production Host and its local inference worker (pitapa79/DIY_IME #310). It performs no
// cross-repository fetch. The zenz model is user-provided, so CI does not run this script.
// usage: node scripts/check-zenzai-host.mjs HOST PRODUCER WASM_WORKER WASMTIME_DLL MODULE RESOURCE_CONTRACT INFERENCE_WORKER LLAMA_RUNTIME
// environment: DIY_IME_ZENZ_MODEL=<zenz-v3 gguf>
import assert from 'node:assert/strict';
import {spawn,spawnSync} from 'node:child_process';
import {copyFileSync,mkdirSync,mkdtempSync,readFileSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve,dirname} from 'node:path';
import {createHash} from 'node:crypto';
import {createInterface} from 'node:readline';
import {setTimeout as delay} from 'node:timers/promises';

const [exe,producer,worker,dll,wasm,policyFile,inferenceWorker,runtime]=process.argv.slice(2);
if(!runtime)throw Error('usage: HOST PRODUCER WASM_WORKER WASMTIME_DLL MODULE RESOURCE_CONTRACT INFERENCE_WORKER LLAMA_RUNTIME');
const modelPath=process.env.DIY_IME_ZENZ_MODEL;if(!modelPath)throw Error('DIY_IME_ZENZ_MODEL is required');
const root=mkdtempSync(join(tmpdir(),'diyime-zenzai-host-'));
const module=readFileSync(wasm),policy=JSON.parse(readFileSync(policyFile,'utf8')).resourceProfiles.bounded;
Object.assign(policy,{retentionMs:60000,maxPhysicalJobs:2,maxQueuedJobs:4});
// Register the model in the Main registry layout (<data>/models/<sha256>.gguf + models.json).
const appData=join(root,'appdata'),models=join(appData,'models');mkdirSync(models,{recursive:true});
const model=readFileSync(modelPath),sha=createHash('sha256').update(model).digest('hex');
copyFileSync(modelPath,join(models,`${sha}.gguf`));
writeFileSync(join(models,'models.json'),JSON.stringify({version:1,models:[{sha256:sha,profile:'zenz',name:'zenz',bytes:model.length,note:''}]}));
const config={packageManager:{dataRoot:join(root,'data'),workspace:join(root,'workers'),worker,runtimeDll:dll,policy:{processMemoryBytes:536870912,wasmMemoryBytes:134217728,fuelPerCall:null,walltimeMs:null,terminationGraceMs:5}},
 permissionRoot:join(root,'permissions'),resourcePolicy:policy,requestBytes:1048576,responseBytes:16777216,
 inference:{bindings:{zenz:{model:sha,threads:4,context:512,memoryBytes:1073741824}},limits:{maxCalls:2,maxRequestBytes:4096,maxContinuationBytes:4096,requestMs:2000,budgetMs:10000},
  workspace:join(root,'workers'),data:appData,worker:resolve(inferenceWorker),runtime:resolve(runtime)}};
const configPath=join(root,'host.json');writeFileSync(configPath,JSON.stringify(config));
function command(args){const r=spawnSync(producer,args,{windowsHide:true,encoding:'utf8'});assert.equal(r.status,0,r.stderr);}
class Client{
 constructor(){this.child=spawn(exe,[configPath],{stdio:'pipe',windowsHide:true});this.errors=[];this.child.stderr.on('data',b=>this.errors.push(b));this.pending=new Map();this.serial=0;
  this.ended=new Promise(resolve=>this.child.on('close',code=>{for(const p of this.pending.values())p.reject(Error('Host ended '+code));this.pending.clear();resolve(code);}));
  createInterface({input:this.child.stdout}).on('line',line=>{const reply=JSON.parse(line),p=this.pending.get(reply.id);if(p){this.pending.delete(reply.id);p.resolve(reply);}});}
 send(operation){const id=String(++this.serial),json=Buffer.from(JSON.stringify({id,operation})),header=Buffer.alloc(12);header.writeUInt32LE(json.length);header.writeBigUInt64LE(0n,4);const promise=new Promise((resolve,reject)=>this.pending.set(id,{resolve,reject}));this.child.stdin.write(Buffer.concat([header,json]));return promise;}
 async call(operation){const r=await this.send(operation);assert(r.ok,JSON.stringify(r.error));return r.data;}
 async close(){this.child.stdin.end();assert.equal(await this.ended,0,Buffer.concat(this.errors).toString());}
}
async function until(check){const end=Date.now()+60000;for(;;){const value=await check();if(value)return value;if(Date.now()>end)throw Error('Host did not settle');await delay(20);}}
let host,sequence=0,revision=1;
function graph(draft){
 const nodes=[{id:'reading',kind:'input.text',version:1},{id:'convert',kind:'text.zenzai-convert',version:1,config:{maxTokens:32}}];
 const edges=[{from:{node:'reading',port:'out'},to:{node:'convert',port:'reading'}}];
 if(draft!==undefined){nodes.push({id:'draft',kind:'e2e.input',version:1,config:{mode:'fixed',text:draft}});edges.push({from:{node:'draft',port:'out'},to:{node:'convert',port:'draft'}});}
 return {version:1,nodes,edges};
}
async function activate(draft){if(host)await host.close();host=new Client();const review=await host.call({method:'prepare',graph:graph(draft)});
 if(review.missing.length)await host.call({method:'approve',reviewId:review.reviewId,ids:review.missing.map(r=>r.id),save:false});
 assert.equal((await host.call({method:'activate',reviewId:review.reviewId})).phase,'ready');sequence=0;revision=1;return review;}
async function convert(reading){const started=performance.now();
 const {receipt}=await host.call({method:'run',request:{startKey:String(++sequence),expectedPlanVersion:'1',targets:[{node:'convert',port:'out'},{node:'convert',port:'candidates'}],input:{revision:revision++,text:reading,mode:'compose'}}});
 const snapshot=await until(async()=>{const {snapshot}=await host.call({method:'getRun',key:receipt.key});return snapshot.state==='terminal'&&Object.values(snapshot.physical).every(n=>n===0)?snapshot:null;});
 const port=name=>snapshot.result.ports.find(p=>p.endpoint.node==='convert'&&p.endpoint.port===name).value;
 assert.equal(port('out').status,'data',JSON.stringify(snapshot));
 return {text:port('out').packet.root.text,candidates:port('candidates').packet.root.options.map(o=>o.value.text),ms:Math.round(performance.now()-started)};}
try{
 const manifest=join(root,'manifest.json'),packed=join(root,'zenzai.diynode');
 // The package declares only inference.use on the fixed logical binding.
 const node={kind:'text.zenzai-convert',version:1,
  inputs:[{port:{id:'reading',dataType:{id:'text-packet',version:1},language:null,root:'text'},required:true},{port:{id:'draft',dataType:{id:'text-packet',version:1},language:null,root:'text'},required:false},{port:{id:'context',dataType:{id:'text-packet',version:1},language:null,root:'text'},required:false}],
  outputs:[{id:'out',dataType:{id:'text-packet',version:1},language:null,root:'text'},{id:'candidates',dataType:{id:'text-packet',version:1},language:null,root:'choice'}],
  configSchema:{type:'object',additionalProperties:false,properties:{maxTokens:{type:'integer',minimum:1,maximum:256}}},defaultConfig:{maxTokens:64}};
 writeFileSync(manifest,JSON.stringify({packageId:'experimental.zenzai-convert',version:'0.1.0',displayName:'Zenzai-style conversion (experimental)',runtime:'wasm32',guestApiVersion:1,node,moduleSha256:createHash('sha256').update(module).digest('hex'),capabilities:[{id:'inference.use',binding:'zenz'}]}));
 command(['pack',manifest,wasm,packed]);command(['import',config.packageManager.dataRoot,join(root,'install'),worker,dll,packed,'--commit']);
 const review=await activate();
 assert(review.requests.some(r=>r.kind==='inferenceUse'&&r.inference.model===sha),'separate inference consent');
 const generated=await convert('きょうはいいてんきですね');
 assert.equal(generated.text,'今日はいい天気ですね');
 await activate('京葉いい天気ですね');
 const corrected=await convert('きょうはいいてんきですね');
 assert.equal(corrected.text,'今日はいい天気ですね');
 assert.deepEqual(corrected.candidates,['今日はいい天気ですね','京葉いい天気ですね']);
 await activate('今日はいい天気ですね');
 const kept=await convert('きょうはいいてんきですね');
 assert.equal(kept.text,'今日はいい天気ですね');assert.deepEqual(kept.candidates,['今日はいい天気ですね']);
 const warm=await convert('きょうはいいてんきですね');assert.equal(warm.text,'今日はいい天気ですね');
 console.log(JSON.stringify({kind:'zenzai-convert-joint',generatedMs:generated.ms,correctedMs:corrected.ms,keptMs:kept.ms,warmVerifyMs:warm.ms}));
 console.log('text.zenzai-convert: generation, draft correction and draft verification through the isolated local inference passed.');
}finally{
 if(host)await host.close();
 if(dirname(root)!==resolve(tmpdir())||!root.startsWith(join(tmpdir(),'diyime-zenzai-host-')))throw Error('unexpected cleanup root');
 rmSync(root,{recursive:true,force:true});
}
