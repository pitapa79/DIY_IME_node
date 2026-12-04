import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { performance } from 'node:perf_hooks';

const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');
const read = (file) => readFileSync(file);
const json = (file) => JSON.parse(read(file));
const writeJson = (file, value) => writeFileSync(file, JSON.stringify(value) + '\n', { flag: 'wx' });
const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');

const packs = {
  primitives: ['demo.branch', 'demo.identity', 'text.select-candidates', 'text.stringify'],
  japanese: ['experimental.hiragana-katakana', 'text.dictionary-exact', 'text.romaji-to-hiragana'],
  optional: ['experimental.flow-branch', 'experimental.text-kana-width', 'experimental.text-regex-replace'],
};
const kinds = Object.values(packs).flat();
const extra = 'demo.uppercase';

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { encoding: 'utf8', cwd: root, ...options });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, `${command} failed: ${result.stderr ?? result.signal}`);
  return result.stdout?.trim();
}

export function filterGuest(source, selected, revision) {
  const matchStart = '    match (kind, version) {\n';
  const start = source.indexOf(matchStart, source.indexOf('fn make_node(')) + matchStart.length;
  const end = source.indexOf('        _ => Err(CoreError::new(', start);
  assert(start >= matchStart.length && end > start, 'unexpected Node dispatch structure');
  const arms = new Map();
  const pattern = /^(?:        #\[cfg\(feature = "[a-z-]+"\)\]\n)?        \("([a-z0-9.-]+)", 1\) => /gm;
  const body = source.slice(start, end);
  const matches = [...body.matchAll(pattern)];
  assert.equal(matches[0]?.index, 0);
  for (const [index, match] of matches.entries()) {
    assert(!arms.has(match[1]), `duplicate dispatch arm: ${match[1]}`);
    arms.set(match[1], body.slice(match.index, matches[index + 1]?.index));
  }
  const subset = selected.map((kind) => {
    assert(arms.has(kind), `missing dispatch arm: ${kind}`);
    return arms.get(kind);
  }).join('');
  const suffix = source.slice(end);
  return source.slice(0, start) + subset + (revision
    ? suffix.replace('guest Node kind/version is not registered', 'trial update: kind/version is not registered')
    : suffix);
}

function template(folder, index, kind) {
  const entry = index.packages.find((item) => item.kind === kind);
  assert(entry, `missing template: ${kind}`);
  assert.equal(entry.file, `${kind}.diynode`);
  const frame = read(join(folder, entry.file));
  assert.equal(frame.length, entry.bytes);
  assert.equal(sha(frame), entry.sha256);
  assert.equal(frame.subarray(0, 8).toString(), 'DIY2NODE');
  assert.equal(frame.readUInt32LE(8), 1);
  const end = 24 + frame.readUInt32LE(12);
  assert.equal(BigInt(frame.length - end), frame.readBigUInt64LE(16));
  const bytes = frame.subarray(24, end);
  const manifest = JSON.parse(bytes);
  assert.equal(manifest.node.kind, kind);
  assert.equal(manifest.moduleSha256, sha(frame.subarray(end)));
  return { manifest, bytes };
}

// Rust's manifest comparison distinguishes integral and floating-point JSON
// numbers. Preserve all template bytes outside the pinned digest field.
export function bindModule(bytes, originalDigest, moduleDigest) {
  assert.match(originalDigest, /^[a-f0-9]{64}$/);
  assert.match(moduleDigest, /^[a-f0-9]{64}$/);
  const prefix = '"moduleSha256":"';
  const token = Buffer.from(prefix + originalDigest + '"');
  const field = bytes.indexOf(token);
  assert(field >= 0 && bytes.indexOf(token, field + token.length) === -1,
    'expected one canonical moduleSha256 field');
  const start = field + Buffer.byteLength(prefix);
  return Buffer.concat([bytes.subarray(0, start), Buffer.from(moduleDigest), bytes.subarray(start + 64)]);
}

function packageFrame(bytes, module) {
  const header = Buffer.alloc(24);
  header.write('DIY2NODE');
  header.writeUInt32LE(1, 8);
  header.writeUInt32LE(bytes.length, 12);
  header.writeBigUInt64LE(BigInt(module.length), 16);
  return Buffer.concat([header, bytes, module]);
}

function main(args) {
  assert.equal(args.length, 5, 'usage: node scripts/probe-independent-packages.mjs OUTPUT OFFICIAL OPTIONAL WASMTIME_DLL SOURCE_SHA');
  const [outputArg, officialArg, optionalArg, dllArg, commit] = args;
  const [output, official, optional, dll] = [outputArg, officialArg, optionalArg, dllArg].map((p) => resolve(p));
  assert.match(commit, /^[a-f0-9]{40}$/);
  assert.equal(run('git', ['rev-parse', 'HEAD']), commit);
  assert.equal(run('git', ['status', '--porcelain']), '');
  assert(output.startsWith(join(root, 'target') + sep), 'output must be a new directory under target');
  const compiler = run('rustc', ['-Vv']);
  assert.match(compiler, /^rustc 1\.90\.0 /);

  const officialIndex = json(join(official, 'official-index.json'));
  const optionalIndex = json(join(optional, 'optional-index.json'));
  for (const index of [officialIndex, optionalIndex]) assert.equal(index.source.commit, commit);
  const manifests = new Map();
  for (const [folder, index] of [[official, officialIndex], [optional, optionalIndex]]) {
    for (const { kind } of index.packages) {
      assert(!manifests.has(kind), `duplicate template: ${kind}`);
      manifests.set(kind, template(folder, index, kind));
    }
  }
  for (const kind of [...kinds, extra]) assert(manifests.has(kind), `missing approved kind: ${kind}`);
  mkdirSync(output);
  const work = join(output, 'work');
  const result = join(output, 'artifacts');
  mkdirSync(work);
  mkdirSync(result);
  const archive = join(work, 'source.tar');
  run('git', ['archive', '--format=tar', '-o', archive, commit]);
  const source = join(work, 'source');
  mkdirSync(source);
  run('tar', ['-xf', archive, '-C', source]);
  const guest = join(source, 'src', 'guest.rs');
  const original = read(guest);

  const notices = join(optional, 'notices');
  cpSync(notices, join(result, 'notices'), { recursive: true });
  const noticeFiles = readdirSync(notices, { recursive: true })
    .map((file) => file.replaceAll('\\', '/')).sort()
    .filter((file) => statSync(join(notices, file)).isFile())
    .map((file) => ({ path: file, sha256: sha(read(join(notices, file))) }));
  const records = [];
  const registry = join(process.env.CARGO_HOME ?? join(process.env.USERPROFILE, '.cargo'), 'registry');

  function build(label, selected, { fresh = false, revision = false, common = false } = {}) {
    const started = performance.now();
    const directory = join(result, label);
    mkdirSync(directory);
    const needsOptional = common || selected.some((kind) => packs.optional.includes(kind));
    const target = join(work, fresh ? "fresh-target-" + label : 'target');
    writeFileSync(guest, common ? original : filterGuest(original.toString().replaceAll('\r\n', '\n'), selected, revision));
    run('cargo', ['build', '--locked', '--release', '--lib', '--target', 'wasm32-unknown-unknown',
      '--target-dir', target, ...(needsOptional ? ['--features', 'adopted-optional'] : [])], {
      cwd: source,
      env: { ...process.env, CARGO_INCREMENTAL: '0',
        CARGO_ENCODED_RUSTFLAGS: [`--remap-path-prefix=${source}=source`, `--remap-path-prefix=${registry}=registry`].join('\x1f') },
    });
    const module = read(join(target, 'wasm32-unknown-unknown', 'release', 'diy_ime2_nodes.wasm'));
    const moduleFile = join(directory, 'guest.wasm');
    writeFileSync(moduleFile, module);
    const buildMs = performance.now() - started;
    const moduleSha256 = sha(module);
    const tested = common ? [...manifests.keys()] : selected;
    const describe = (kind) => ({ apiVersion: 1, node: { kind, version: 1 }, operation: { method: 'describe' } });
    const rejected = [...manifests.keys()].filter((kind) => !tested.includes(kind));
    rejected.push('experimental.text-dictionary-prefix');
    const requests = [...tested.map(describe), ...tested.map((kind) => ({
      ...describe(kind), operation: { method: 'validate', config: manifests.get(kind).manifest.node.defaultConfig },
    })), ...rejected.map(describe)];
    const requestFile = join(work, 'request.json');
    writeFileSync(requestFile, JSON.stringify(requests));
    const replies = JSON.parse(run('pwsh', ['-NoProfile', '-File', join(root, 'scripts', 'invoke-isolated-probe.ps1'),
      '-RuntimeDll', dll, '-Wasm', moduleFile, '-Request', requestFile]));
    assert.equal(replies.length, requests.length);
    tested.forEach((kind, index) => {
      const expected = manifests.get(kind).manifest;
      assert.equal(replies[index].ok, true, kind);
      assert.deepEqual(replies[index].data, expected.node, kind);
      assert.deepEqual(replies[index + tested.length].data, { valid: true }, kind);
    });
    for (const reply of replies.slice(tested.length * 2)) {
      assert.equal(reply.ok, false);
      assert.equal(reply.error.code, 'unknown-kind');
    }
    const packages = selected.map((kind) => {
      const { manifest, bytes } = manifests.get(kind);
      const rebound = bindModule(bytes, manifest.moduleSha256, moduleSha256);
      const frame = packageFrame(rebound, module);
      const file = `${kind}.diynode`;
      writeFileSync(join(directory, file), frame);
      return { kind, file, packageId: manifest.packageId, version: manifest.version,
        nodeVersion: manifest.node.version, guestApiVersion: manifest.guestApiVersion,
        manifestSha256: sha(rebound), sha256: sha(frame), bytes: frame.length };
    });
    const record = { label, buildMs, features: needsOptional ? ['adopted-optional'] : [],
      moduleSha256, moduleBytes: module.length, packages };
    records.push(record);
    return record;
  }

  const common = build('shared', kinds, { common: true });
  assert.equal(common.moduleSha256, optionalIndex.module.sha256, 'shared build differs from verified baseline');
  for (const [name, members] of Object.entries(packs)) build(`pack-${name}`, members);
  const nodes = new Map(kinds.map((kind) => [kind, build(`node-${kind}`, [kind])]));
  const before = nodes.get('demo.identity');
  const same = build('rebuild-demo.identity', ['demo.identity'], { fresh: true });
  assert.equal(same.moduleSha256, before.moduleSha256);
  assert.deepEqual(same.packages, before.packages);
  const changed = build('updated-demo.identity', ['demo.identity'], { revision: true });
  assert.notEqual(changed.packages[0].sha256, before.packages[0].sha256);
  const added = build(`added-${extra}`, [extra]);
  const unaffected = build('unaffected-text.romaji-to-hiragana', ['text.romaji-to-hiragana'], { fresh: true });
  assert.deepEqual(unaffected.packages, nodes.get('text.romaji-to-hiragana').packages);
  writeJson(join(result, 'trial-index.json'), {
    formatVersion: 1, trialOnly: true, sourceRepository: 'pitapa79/DIY_IME_node', sourceCommit: commit,
    rustc: compiler, target: 'wasm32-unknown-unknown', profile: 'release',
    cargoLockSha256: sha(read(join(source, 'Cargo.lock'))),
    sdkProvenance: readdirSync(join(source, 'sdk')).filter((name) => name.endsWith('.provenance.json'))
      .sort().map((file) => ({ file, sha256: sha(read(join(source, 'sdk', file))) })),
    baselineIndexes: { official: sha(read(join(official, 'official-index.json'))), optional: sha(read(join(optional, 'optional-index.json'))) },
    githubRunId: process.env.GITHUB_RUN_ID ?? null, githubRunAttempt: process.env.GITHUB_RUN_ATTEMPT ?? null,
    runtimeDllSha256: sha(read(dll)), noticeFiles,
    changes: { original: before.label, rebuild: same.label, update: changed.label, added: added.label, unaffected: unaffected.label },
    modules: records,
  });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main(process.argv.slice(2));
