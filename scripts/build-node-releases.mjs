// Independent Node releases (Node #136): one Wasm module and one DIY2NODE
// package per approved kind, versioned by releases/node-releases.json.
//
// Check (CI):   node scripts/build-node-releases.mjs --commit SHA --output DIR \
//                 --runtime-dll DLL --probe WASM_PROBE [--isolation-probe EXE] [--isolation-test]
// Update ledger: node scripts/build-node-releases.mjs --update-ledger --runtime-dll DLL --probe WASM_PROBE
//
// A check rebuilds every kind and refuses any module or package that differs
// from the ledger. --update-ledger rebuilds, raises the patch version of each
// changed kind and rewrites the ledger; review and commit that change.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
export const ledgerPath = join(root, 'releases', 'node-releases.json');
export const companionLedgerPath = join(root, 'releases', 'companions.json');
export const INITIAL_VERSION = '0.2.0';
const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');
const SEMVER = /^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/;
const KIND = /^[a-z0-9][a-z0-9.-]{0,126}[a-z0-9]$/;
const FEATURES = new Set(['adopted-optional']);
// Approved service Nodes that live in their own crate (Node #140). They are built
// without the kind selection and request the authority listed here.
export const SERVICE_CRATES = {
  'experimental.dictionary-exact-merge': {
    package: 'dictionary-exact-merge', wasm: 'dictionary_exact_merge.wasm', capabilities: [],
  },
  'experimental.learning-rerank': {
    package: 'learning-rerank', wasm: 'learning_rerank.wasm', capabilities: [],
  },
  // The package describes the Node and checks settings. Its companions build the
  // index and search it; the Host pins both by SHA-256 (DIY_IME #424).
  'text.dictionary-lattice': {
    package: 'diyime2-dictionary-lattice-guest', wasm: 'diyime2_dictionary_lattice_guest.wasm',
    capabilities: [{ id: 'dictionary.read', binding: 'lattice' }],
    companions: [
      { file: 'lattice-dictionary-consumer.wasm', features: ['consumer'] },
      { file: 'lattice-dictionary-producer.wasm', features: ['producer'] },
    ],
  },
  'text.zenzai-convert': {
    package: 'diyime2-zenzai-convert-guest', wasm: 'diyime2_zenzai_convert_guest.wasm',
    capabilities: [{ id: 'inference.use', binding: 'zenz' }],
  },
};

export function readLedger(bytes) {
  const ledger = JSON.parse(bytes);
  assert.equal(ledger.formatVersion, 1, 'unsupported release ledger');
  assert(Array.isArray(ledger.releases), 'release ledger needs releases');
  let previous = '';
  for (const release of ledger.releases) {
    assert.deepEqual(Object.keys(release).sort(),
      ['features', 'kind', 'moduleBytes', 'moduleSha256', 'packageBytes', 'packageSha256', 'version']);
    assert.match(release.kind, KIND);
    assert(release.kind > previous, `release ledger must be sorted without duplicates: ${release.kind}`);
    previous = release.kind;
    assert.match(release.version, SEMVER, `${release.kind} version`);
    assert(Array.isArray(release.features) && release.features.every((f) => FEATURES.has(f)), `${release.kind} features`);
    assert.match(release.moduleSha256, /^[a-f0-9]{64}$/);
    assert.match(release.packageSha256, /^[a-f0-9]{64}$/);
    assert(Number.isSafeInteger(release.moduleBytes) && release.moduleBytes > 0);
    assert(Number.isSafeInteger(release.packageBytes) && release.packageBytes > release.moduleBytes);
  }
  return ledger;
}

export function encodeLedger(ledger) {
  const releases = [...ledger.releases].sort((a, b) => (a.kind < b.kind ? -1 : 1)).map((r) => ({
    kind: r.kind, version: r.version, features: r.features,
    moduleSha256: r.moduleSha256, moduleBytes: r.moduleBytes,
    packageSha256: r.packageSha256, packageBytes: r.packageBytes,
  }));
  return JSON.stringify({ formatVersion: 1, releases }, null, 1) + '\n';
}

export function encodeCompanions(companions) {
  return JSON.stringify({ formatVersion: 1, companions: companions.map((c) => ({
    kind: c.kind, file: c.file, sha256: c.sha256, bytes: c.bytes,
  })) }, null, 1) + '\n';
}

export function bumpPatch(version) {
  const [, major, minor, patch] = version.match(SEMVER);
  return `${major}.${minor}.${Number(patch) + 1}`;
}

// Decide the next ledger from freshly built modules. Unchanged kinds keep
// their release; a changed module raises the patch version.
export function planLedger(previous, built) {
  const known = new Map(previous.map((release) => [release.kind, release]));
  const changes = [];
  const releases = built.map(({ kind, features, moduleSha256, moduleBytes }) => {
    const old = known.get(kind);
    if (old && old.moduleSha256 === moduleSha256 && old.moduleBytes === moduleBytes
      && JSON.stringify(old.features) === JSON.stringify(features)) return { ...old };
    changes.push({ kind, from: old?.version ?? null, to: old ? bumpPatch(old.version) : INITIAL_VERSION });
    return { kind, version: old ? bumpPatch(old.version) : INITIAL_VERSION, features, moduleSha256, moduleBytes,
      packageSha256: null, packageBytes: null };
  });
  const removed = previous.filter((release) => !built.some((b) => b.kind === release.kind)).map((r) => r.kind);
  return { releases, changes, removed };
}

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { encoding: 'utf8', cwd: root, maxBuffer: 256 * 1024 * 1024, ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) throw Error(`${command} ${args.join(' ')} failed:\n${result.stderr}\n${result.stdout}`);
  return result.stdout.trim();
}

function registryPath() {
  return resolve(join(process.env.CARGO_HOME ?? join(process.env.USERPROFILE ?? process.env.HOME, '.cargo'), 'registry'));
}

// Build one kind into `modules/<kind>.wasm` from the source tree at `source`.
export function buildKind(source, target, kind, features, modules, companion = null) {
  const service = SERVICE_CRATES[kind];
  assert(!service || !features.length, `${kind}: a service crate takes no features`);
  if (companion) features = companion.features;
  // `cargo rustc` gives the cfg to this crate only, so dependencies stay shared
  // between kinds and the default build (no cfg) is untouched.
  run('cargo', ['rustc', '--locked', '--release', '--lib', '--target', 'wasm32-unknown-unknown',
    '--target-dir', target, ...(features.length ? ['--features', features.join(',')] : []),
    ...(service ? ['-p', service.package] : ['--', '--cfg', 'diyime_select', '--cfg', `diyime_kind="${kind}"`])], {
    cwd: source,
    env: {
      ...process.env, CARGO_INCREMENTAL: '0', RUSTFLAGS: '',
      CARGO_ENCODED_RUSTFLAGS: [`--remap-path-prefix=${source}=source`, `--remap-path-prefix=${registryPath()}=registry`].join('\x1f'),
    },
  });
  const module = readFileSync(join(target, 'wasm32-unknown-unknown', 'release', service?.wasm ?? 'diy_ime2_nodes.wasm'));
  const text = module.toString('latin1').toLowerCase();
  for (const path of [source, registryPath()]) {
    for (const form of [path, path.replaceAll('\\', '/')]) {
      assert(!text.includes(form.toLowerCase()), `${kind}: module contains an unremapped build path`);
    }
  }
  // Installation asks a package without granting reads, so it must import nothing.
  if (!companion) assert.deepEqual(WebAssembly.Module.imports(new WebAssembly.Module(module)), [], `${kind}: package module has imports`);
  writeFileSync(join(modules, companion?.file ?? `${kind}.wasm`), module, { flag: 'wx' });
  return { kind, features, moduleSha256: sha(module), moduleBytes: module.length };
}

// Modules that prepare data for a released kind. They are not packages.
function buildCompanions(target, kinds, output) {
  return Object.entries(SERVICE_CRATES).filter(([kind, s]) => s.companions && kinds.includes(kind)).flatMap(([kind, s]) => s.companions.map((companion) => {
    const built = buildKind(root, target, kind, [], output, companion);
    return { kind, file: companion.file, sha256: built.moduleSha256, bytes: built.moduleBytes };
  }));
}

// Ask the actual module: its own kind answers with the packaged definition and
// validates its default config; every other approved kind is refused.
function proveModule({ kind, module, manifest, kinds, dll, probe, isolationProbe, work }) {
  const describe = (k) => ({ apiVersion: 1, node: { kind: k, version: 1 }, operation: { method: 'describe' } });
  const others = kinds.filter((k) => k !== kind);
  const requests = [describe(kind), { ...describe(kind), operation: { method: 'validate', config: manifest.node.defaultConfig } },
    ...others.map(describe)];
  const requestFile = join(work, `request-${kind}.json`);
  writeFileSync(requestFile, JSON.stringify(requests));
  let replies;
  if (isolationProbe) {
    const reply = JSON.parse(run(isolationProbe, ['wasm', probe, dll, module, requestFile]));
    assert(reply.kind === 'appcontainer-wasm' && reply.physicalExit === true && reply.profileDeleted === true,
      `${kind}: isolated Worker completion was not confirmed`);
    replies = reply.result;
  } else {
    replies = JSON.parse(run(probe, [dll, module, requestFile]));
  }
  assert.equal(replies.length, requests.length, `${kind}: reply count`);
  assert.equal(replies[0].ok, true, `${kind}: describe refused`);
  assert.deepEqual(replies[0].data, manifest.node, `${kind}: actual definition differs from package`);
  assert.deepEqual(replies[1].data, { valid: true }, `${kind}: default config refused`);
  for (const reply of replies.slice(2)) {
    assert(reply.ok === false && reply.error.code === 'unknown-kind', `${kind}: module answers another kind`);
  }
  return requests.length;
}

function readPackage(file) {
  const frame = readFileSync(file);
  assert.equal(frame.subarray(0, 8).toString('latin1'), 'DIY2NODE');
  assert.equal(frame.readUInt32LE(8), 1);
  const end = 24 + frame.readUInt32LE(12);
  assert.equal(BigInt(frame.length - end), frame.readBigUInt64LE(16));
  return { frame, manifest: JSON.parse(frame.subarray(24, end)), module: frame.subarray(end) };
}

function produce(producer, ledgerFile, modules, commit, output) {
  run(producer, ['--independent', ledgerFile, modules, commit, output]);
  return JSON.parse(readFileSync(join(output, 'node-release-index.json')));
}

// Copy the committed source, edit one Node and the dispatch table, and show
// that only the edited kind changes. This is the "unrelated identity does not
// move" guarantee in executable form.
function isolationTest(commit, work, ledger) {
  const source = join(work, 'isolation-source');
  mkdirSync(source);
  const archive = join(work, 'isolation.tar');
  run('git', ['archive', '--format=tar', '-o', archive, commit]);
  // Relative paths keep both GNU and Windows tar from reading a drive letter as a host.
  run('tar', ['-xf', '../isolation.tar'], { cwd: source });
  const edited = 'experimental.text-trim';
  const nodeFile = join(source, 'src', 'nodes', 'text_trim', 'mod.rs');
  const registry = join(source, 'src', 'guest', 'registry.rs');
  const table = readFileSync(registry, 'utf8');
  const first = '    "demo.branch" =>';
  assert(table.includes(first), 'isolation test needs the dispatch table');
  writeFileSync(registry, table.replace(first,
    '    // A newly added Node shifts the table without moving other kinds.\n' +
    '    "isolation.added" => crate::compat::demo::Identity,\n' + first));
  // Edit an observable string of the edited Node so its module must change.
  const nodeSource = readFileSync(nodeFile, 'utf8');
  const message = '"expected an object"';
  assert.equal(nodeSource.split(message).length, 2, 'isolation test needs one text-trim error message');
  writeFileSync(nodeFile, nodeSource.replace(message, '"expected an object (isolation edit)"'));
  const modules = join(work, 'isolation-modules');
  mkdirSync(modules);
  const target = join(work, 'isolation-target');
  const results = {};
  for (const kind of ['demo.identity', 'text.romaji-to-hiragana', edited, 'experimental.text-regex-replace']) {
    const release = ledger.releases.find((r) => r.kind === kind);
    results[kind] = buildKind(source, target, kind, release.features, modules);
    const same = results[kind].moduleSha256 === release.moduleSha256;
    assert.equal(same, kind !== edited, `${kind}: isolation result ${same ? 'unchanged' : 'changed'}`);
  }
  return Object.fromEntries(Object.entries(results).map(([kind, r]) => [kind, r.moduleSha256]));
}

function main(argv) {
  const { values } = parseArgs({
    args: argv, options: {
      commit: { type: 'string' }, output: { type: 'string' }, 'update-ledger': { type: 'boolean' },
      'runtime-dll': { type: 'string' }, probe: { type: 'string' }, 'isolation-probe': { type: 'string' },
      producer: { type: 'string' }, 'isolation-test': { type: 'boolean' }, add: { type: 'string', multiple: true },
    },
  });
  const update = Boolean(values['update-ledger']);
  const compiler = run('rustc', ['-Vv']);
  assert.match(compiler, /^rustc 1\.90\.0 /, 'independent releases require Rust 1.90.0');
  const dll = resolve(values['runtime-dll'] ?? join(root, 'target/tools/wasmtime50/wasmtime-v50.0.1-x86_64-windows-c-api/lib/wasmtime.dll'));
  const probe = resolve(values.probe ?? join(root, 'target/official-build/debug/examples/wasm_runtime_probe.exe'));
  const isolationProbe = values['isolation-probe'] ? resolve(values['isolation-probe']) : null;
  const head = run('git', ['rev-parse', 'HEAD']);
  const commit = values.commit ?? head;
  assert.match(commit, /^[a-f0-9]{40}$/);
  if (!update) {
    assert.equal(head, commit, 'check the exact source commit');
    assert.equal(run('git', ['status', '--porcelain']), '', 'check a clean checkout');
  }
  // Only the first --update-ledger (with --add for every approved kind) may start without a ledger.
  const ledgerBytes = existsSync(ledgerPath) || !update ? readFileSync(ledgerPath) : null;
  const ledger = ledgerBytes ? readLedger(ledgerBytes) : { formatVersion: 1, releases: [] };

  const target = join(root, 'target', 'node-release-build');
  mkdirSync(join(root, 'target'), { recursive: true });
  const work = mkdtempSync(join(root, 'target', 'node-release-work-'));
  const modules = join(work, 'modules');
  mkdirSync(modules);
  run('cargo', ['build', '--locked', '--release', '--example', 'official_packages', '--features', 'adopted-optional',
    '--target-dir', join(root, 'target', 'node-release-producer')]);
  const producer = resolve(values.producer ?? join(root, 'target', 'node-release-producer', 'release', 'examples', 'official_packages.exe'));

  const wanted = ledger.releases.map(({ kind, features }) => ({ kind, features }));
  for (const spec of values.add ?? []) {
    assert(update, '--add belongs to --update-ledger');
    const [kind, featureList = ''] = spec.split(':');
    assert.match(kind, KIND);
    assert(!wanted.some((w) => w.kind === kind), `${kind} is already released`);
    wanted.push({ kind, features: featureList ? featureList.split(',') : [] });
  }
  wanted.sort((a, b) => (a.features.join() + a.kind < b.features.join() + b.kind ? -1 : 1));
  const started = Date.now();
  const built = wanted.map(({ kind, features }) => buildKind(root, target, kind, features, modules))
    .sort((a, b) => (a.kind < b.kind ? -1 : 1));
  const companionModules = join(work, 'companions');
  mkdirSync(companionModules);
  const companions = buildCompanions(target, wanted.map((w) => w.kind), companionModules);
  const buildSeconds = Math.round((Date.now() - started) / 1000);

  if (update) {
    const plan = planLedger(ledger.releases, built);
    // The producer recomputes each package; fill the ledger from its index.
    const draftFile = join(work, 'draft-ledger.json');
    writeFileSync(draftFile, JSON.stringify({ formatVersion: 1, releases: plan.releases }));
    const index = produce(producer, draftFile, modules, commit, join(work, 'draft-packages'));
    for (const release of plan.releases) {
      const entry = index.packages.find((p) => p.kind === release.kind);
      if (release.packageSha256 !== null) assert.equal(entry.sha256, release.packageSha256, `${release.kind} package`);
      release.packageSha256 = entry.sha256;
      release.packageBytes = entry.bytes;
    }
    const next = encodeLedger({ releases: plan.releases });
    readLedger(next);
    mkdirSync(dirname(ledgerPath), { recursive: true });
    writeFileSync(ledgerPath, next);
    writeFileSync(companionLedgerPath, encodeCompanions(companions));
    console.log(JSON.stringify({ updated: ledgerPath, changes: plan.changes, removed: plan.removed, buildSeconds }, null, 1));
    rmSync(work, { recursive: true, force: true });
    return;
  }

  assert(values.output, 'provide --output');
  const output = resolve(values.output);
  assert(output.startsWith(join(root, 'target') + sep), 'output must be a new directory under target');
  const changed = built.filter((b) => {
    const r = ledger.releases.find((x) => x.kind === b.kind);
    return r.moduleSha256 !== b.moduleSha256 || r.moduleBytes !== b.moduleBytes;
  });
  if (changed.length) {
    throw Error(`modules differ from releases/node-releases.json: ${changed.map((c) => c.kind).join(', ')}\n` +
      'Run node scripts/build-node-releases.mjs --update-ledger and commit the reviewed ledger.');
  }
  assert.equal(readFileSync(companionLedgerPath, 'utf8').replaceAll('\r\n', '\n'), encodeCompanions(companions),
    'companion modules differ from releases/companions.json');
  const index = produce(producer, ledgerPath, modules, commit, output);
  assert.equal(index.formatVersion, 2);
  assert.equal(index.source.commit, commit);
  assert.equal(index.source.releaseLedgerSha256, sha(ledgerBytes));
  const kinds = ledger.releases.map((r) => r.kind);
  let proofs = 0;
  let dictionary = 0;
  for (const release of ledger.releases) {
    const entry = index.packages.find((p) => p.kind === release.kind);
    assert.equal(entry.sha256, release.packageSha256);
    assert.equal(entry.version, release.version);
    const file = join(output, entry.file);
    const { frame, manifest, module } = readPackage(file);
    assert.equal(sha(frame), release.packageSha256);
    assert.equal(sha(module), release.moduleSha256);
    assert.equal(manifest.version, release.version);
    assert.equal(manifest.moduleSha256, release.moduleSha256);
    assert.equal(manifest.packageId, `official.${release.kind}`);
    if (release.kind === 'text.dictionary-exact') {
      dictionary++;
      assert.deepEqual(manifest.capabilities, [{ id: 'dictionary.read', binding: 'dictionary' }]);
    } else if (SERVICE_CRATES[release.kind]) {
      assert.deepEqual(manifest.capabilities, SERVICE_CRATES[release.kind].capabilities, `${release.kind} authority`);
    } else {
      assert.deepEqual(manifest.capabilities, [], `${release.kind} requests no authority`);
    }
    proofs += proveModule({ kind: release.kind, module: join(modules, `${release.kind}.wasm`), manifest, kinds, dll, probe,
      isolationProbe, work });
  }
  assert.equal(dictionary, 1);
  assert.equal(readdirSync(output).length, ledger.releases.length + 1, 'unexpected output files');
  mkdirSync(output + '.companions');
  for (const { file } of companions) copyFileSync(join(companionModules, file), join(output + '.companions', file));
  const isolation = values['isolation-test'] ? isolationTest(commit, work, ledger) : null;
  const receipt = {
    formatVersion: 1, sourceRepository: 'pitapa79/DIY_IME_node', sourceCommit: commit,
    rustc: compiler.split(/\r?\n/), target: 'wasm32-unknown-unknown', profile: 'release',
    pathRemapping: ['workspace=source', 'cargo-registry=registry'], selection: 'cargo rustc --cfg diyime_select --cfg diyime_kind',
    releaseLedgerSha256: sha(ledgerBytes), indexSha256: sha(readFileSync(join(output, 'node-release-index.json'))),
    producerSha256: sha(readFileSync(producer)), runtimeDllSha256: sha(readFileSync(dll)),
    companions, packages: ledger.releases.length, actualDefinitionProofs: proofs, isolatedProof: Boolean(isolationProbe),
    isolationTest: isolation, buildSeconds,
    githubRunId: process.env.GITHUB_RUN_ID ?? null, githubRunAttempt: process.env.GITHUB_RUN_ATTEMPT ?? null,
  };
  writeFileSync(output + '.build-receipt.json', JSON.stringify(receipt, null, 1) + '\n', { flag: 'wx' });
  rmSync(work, { recursive: true, force: true });
  console.log(`Independent releases: ${ledger.releases.length} packages match the ledger; ${proofs} actual-Wasm answers` +
    `${isolationProbe ? ' in AppContainer' : ''}${isolation ? '; unrelated kinds unchanged after an edit' : ''}.`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { main(process.argv.slice(2)); } catch (error) { console.error(error.message); process.exit(1); }
}
