// Run against the independently built Wasm guest, without any imports.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const {instance} = await WebAssembly.instantiate(readFileSync(process.argv[2]), {});
const guest = instance.exports;
function call(operation) {
  const bytes = Buffer.from(JSON.stringify({apiVersion:1,
    node:{kind:'experimental.learning-rerank',version:1},operation}));
  const ptr = guest.diyime_alloc(bytes.length);
  new Uint8Array(guest.memory.buffer,ptr,bytes.length).set(bytes);
  const reply = guest.diyime_call(ptr,bytes.length);
  try {
    return JSON.parse(Buffer.from(guest.memory.buffer,Number(reply & 0xffffffffn),Number(reply >> 32n)).toString());
  } finally { guest.diyime_release_reply(); }
}
const row = (text,score) => ({value:{type:'text',text},score});
const data = (...options) => ({state:'data',packet:{version:1,root:{type:'choice',options}}});
const run = (inputs) => call({method:'execute',inputs,config:{}});
assert.equal(call({method:'describe'}).ok,true);
const candidates = data(row('交渉',90),row('高尚',60),row('校章',30));
const learned = run({candidates,learned:data(row('校章',1))});
assert.equal(learned.ok,true,JSON.stringify(learned));
assert.deepEqual(learned.data.out.packet.root.options,[row('校章',91),row('交渉',90),row('高尚',60)]);
assert.deepEqual(run({candidates,learned:{state:'noOutput'}}).data.out,candidates);
assert.deepEqual(run({candidates,learned:data(row('香水',5))}).data.out,candidates);
assert.equal(run({learned:data(row('a',1))}).ok,false);
// #419：抑制は学習より強く、重みは学習より先。
const plain = (text) => ({value:{type:'text',text}});
const adjusted = run({candidates,learned:data(row('校章',1)),weights:data(row('高尚',3)),suppressed:data(plain('交渉'))});
assert.equal(adjusted.ok,true,JSON.stringify(adjusted));
assert.deepEqual(adjusted.data.out.packet.root.options,[row('高尚',92),row('校章',91)]);
assert.equal(call({method:'execute',inputs:{candidates},config:{boost:1}}).ok,false);
console.log('Wasm learning rerank OK');
