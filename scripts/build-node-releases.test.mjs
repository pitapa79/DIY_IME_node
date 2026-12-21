import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { companionLedgerPath, encodeCompanions, INITIAL_VERSION, SERVICE_CRATES, bumpPatch, encodeLedger, ledgerPath, planLedger, readLedger } from './build-node-releases.mjs';

const hash = (c) => c.repeat(64);
const release = (kind, version, module, extra = {}) => ({
  kind, version, features: [], moduleSha256: hash(module), moduleBytes: 100,
  packageSha256: hash('f'), packageBytes: 200, ...extra,
});

test('committed ledger is canonical and lists every approved kind once', () => {
  const bytes = readFileSync(ledgerPath, 'utf8');
  const ledger = readLedger(bytes);
  assert.equal(encodeLedger(ledger), bytes.replaceAll('\r\n', '\n'));
  assert.equal(ledger.releases.length, 60);
  const merge = ledger.releases.find(r => r.kind === 'experimental.dictionary-exact-merge');
  assert.deepEqual(merge.features, []);
  assert.deepEqual(SERVICE_CRATES[merge.kind].capabilities, []);
  const rerank = ledger.releases.find(r => r.kind === 'experimental.learning-rerank');
  assert.deepEqual(rerank.features, []);
  assert.deepEqual(SERVICE_CRATES[rerank.kind].capabilities, []);
  assert.deepEqual(ledger.releases.filter((r) => SERVICE_CRATES[r.kind]).map((r) => r.kind), Object.keys(SERVICE_CRATES));
  const lattice = ledger.releases.find(r => r.kind === 'text.dictionary-lattice');
  assert.deepEqual(lattice.features, []);
  assert.deepEqual(SERVICE_CRATES[lattice.kind].capabilities, [{ id: 'dictionary.read', binding: 'lattice' }]);
  const companionBytes = readFileSync(companionLedgerPath, 'utf8').replaceAll('\r\n', '\n');
  const { companions } = JSON.parse(companionBytes);
  assert.equal(encodeCompanions(companions), companionBytes);
  assert.deepEqual(companions.map((c) => [c.kind, c.file]), [[lattice.kind, 'lattice-dictionary-consumer.wasm'], [lattice.kind, 'lattice-dictionary-producer.wasm']]);
  for (const c of companions) assert.match(c.sha256, /^[a-f0-9]{64}$/);
  const optional = ledger.releases.filter((r) => r.features.includes('adopted-optional'));
  assert.equal(optional.length, 8);
});

test('ledger rejects unsorted, duplicate, unknown and malformed entries', () => {
  const good = { formatVersion: 1, releases: [release('a.one', '0.2.0', 'a'), release('b.two', '0.2.0', 'b')] };
  readLedger(JSON.stringify(good));
  for (const bad of [
    { ...good, releases: [...good.releases].reverse() },
    { ...good, releases: [good.releases[0], good.releases[0]] },
    { ...good, formatVersion: 2 },
    { ...good, releases: [release('a.one', '0.2', 'a')] },
    { ...good, releases: [release('a.one', '01.2.0', 'a')] },
    { ...good, releases: [release('a.one', '0.2.0', 'a', { features: ['opt-in-nodes'] })] },
    { ...good, releases: [release('a.one', '0.2.0', 'a', { extra: true })] },
    { ...good, releases: [release('A.one', '0.2.0', 'a')] },
  ]) assert.throws(() => readLedger(JSON.stringify(bad)));
});

test('only a changed module moves its version; new kinds start at the initial version', () => {
  const previous = [release('a.one', '0.2.0', 'a'), release('b.two', '0.2.9', 'b'), release('c.gone', '0.2.0', 'c')];
  const built = [
    { kind: 'a.one', features: [], moduleSha256: hash('a'), moduleBytes: 100 },
    { kind: 'b.two', features: [], moduleSha256: hash('d'), moduleBytes: 100 },
    { kind: 'd.new', features: [], moduleSha256: hash('e'), moduleBytes: 100 },
  ];
  const plan = planLedger(previous, built);
  assert.deepEqual(plan.releases[0], previous[0]);
  assert.equal(plan.releases[1].version, '0.2.10');
  assert.equal(plan.releases[1].packageSha256, null);
  assert.equal(plan.releases[2].version, INITIAL_VERSION);
  assert.deepEqual(plan.changes.map((c) => c.kind), ['b.two', 'd.new']);
  assert.deepEqual(plan.removed, ['c.gone']);
  assert.equal(bumpPatch('1.4.9'), '1.4.10');
});

test('a feature change alone is a new release', () => {
  const previous = [release('a.one', '0.2.0', 'a')];
  const plan = planLedger(previous, [{ kind: 'a.one', features: ['adopted-optional'], moduleSha256: hash('a'), moduleBytes: 100 }]);
  assert.equal(plan.releases[0].version, '0.2.1');
});
