// Run against the independently built Wasm guest, without any imports.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const {instance} = await WebAssembly.instantiate(readFileSync(process.argv[2]), {});
const guest = instance.exports;
function call(operation) {
  const bytes = Buffer.from(JSON.stringify({apiVersion:1,
    node:{kind:'experimental.dictionary-exact-merge',version:1},operation}));
  const ptr = guest.diyime_alloc(bytes.length);
  new Uint8Array(guest.memory.buffer,ptr,bytes.length).set(bytes);
  const reply = guest.diyime_call(ptr,bytes.length);
  try {
    return JSON.parse(Buffer.from(guest.memory.buffer,Number(reply & 0xffffffffn),Number(reply >> 32n)).toString());
  } finally { guest.diyime_release_reply(); }
}
const row = (text,score) => ({value:{type:'text',text},score});
const data = (...options) => ({state:'data',packet:{version:1,root:{type:'choice',options}}});
const run = (inputs,count=2) => call({method:'execute',inputs,config:{count}});
const a = data(row('語',-1),row('五',0));
const b = data(row('語',99),row('碁',4));
const miss = data(row('ご'));
assert.equal(call({method:'describe'}).ok,true);
const result = run({b,a,c:{state:'noOutput'},d:{state:'noOutput'}});
assert.equal(result.ok,true,JSON.stringify(result));
assert.deepEqual(result.data.out.packet.root.options,[row('語',-1),row('五',0),row('碁',4)]);
assert.deepEqual(run({a:miss,b}).data.out,b);
assert.equal(run({a:miss,b:miss}).data.out.packet.root.options.length,1);
assert.equal(run({a}).ok,false);
assert.equal(run({a,b:{state:'noOutput'}}).ok,false);
assert.equal(run({a,b,c:a,d:b},4).ok,true);
console.log('Wasm exact merge OK');
