// Scratch only: writes probe request batches for the opt-level comparison.
import fs from 'node:fs';
const out = process.argv[2];
const text = t => ({state:'data',packet:{version:1,root:{type:'text',text:t}}});
const req = (kind, op) => ({apiVersion:1,node:{kind,version:1},operation:op});
const choice = (n, dup) => ({state:'data',packet:{version:1,root:{type:'choice',options:Array.from({length:n},(_, i)=>({value:{type:'text',text:`候補${dup?i%Math.max(1,n>>1):i}今日はいい天気`,meta:{reading:'きょうはいいてんき',sourceSpan:[0,9]}},score:-i*0.37}))}}});
const seq = n => ({state:'data',packet:{version:1,root:{type:'sequence',items:Array.from({length:n},(_, i)=>({type:'text',text:`文節${i}`,meta:{reading:`ぶんせつ${i}`,sourceSpan:[i,i+1]}}))}}});
const cases = [
  ['describe', 1000, req('text.select-candidates',{method:'describe'})],
  ['romaji19', 1000, req('text.romaji-to-hiragana',{method:'execute',config:{overrides:[],unknown:'preserve'},inputs:{in:text('kyouhaiitenkidesune')},mode:'compose'})],
  ['romaji190', 1000, req('text.romaji-to-hiragana',{method:'execute',config:{overrides:[],unknown:'preserve'},inputs:{in:text('kyouhaiitenkidesune'.repeat(10))},mode:'compose'})],
  ['select10', 1000, req('text.select-candidates',{method:'execute',config:{unscored:0.0},inputs:{in:choice(10)}})],
  ['select200', 200, req('text.select-candidates',{method:'execute',config:{unscored:0.0},inputs:{in:choice(200)}})],
  ['stringify100', 500, req('text.stringify',{method:'execute',config:{},inputs:{in:seq(100)}})],
  ['dedup20', 1000, req('experimental.choice-deduplicate',{method:'execute',config:{},inputs:{in:choice(20,true)}})],
  ['dedup200', 200, req('experimental.choice-deduplicate',{method:'execute',config:{},inputs:{in:choice(200,true)}})],
  ['dedup2000', 20, req('experimental.choice-deduplicate',{method:'execute',config:{},inputs:{in:choice(2000,true)}})],
];
fs.mkdirSync(out, {recursive: true});
for (const [name, n, r] of cases) {
  fs.writeFileSync(`${out}/${name}-1.json`, JSON.stringify([r]));
  fs.writeFileSync(`${out}/${name}-1-single.json`, JSON.stringify(r));
  fs.writeFileSync(`${out}/${name}-${n}.json`, JSON.stringify(Array(n).fill(r)));
}
console.log(cases.map(([name, n]) => `${name}:${n}`).join(' '));
