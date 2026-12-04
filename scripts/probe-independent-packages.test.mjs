import assert from 'node:assert/strict';
import test from 'node:test';
import { bindModule } from './probe-independent-packages.mjs';

const before = 'a'.repeat(64);
const after = 'b'.repeat(64);
const digestField = '"moduleSha256":"' + before + '"';

test('rebinds the module while preserving exact template bytes', () => {
  const template = '{"node":{"defaultConfig":{"unscored":0.0}},"displayName":"試験",' + digestField + '}\n';
  const expected = template.replace(digestField, '"moduleSha256":"' + after + '"');
  assert.deepEqual(bindModule(Buffer.from(template), before, after), Buffer.from(expected));
});

test('rejects a missing or ambiguous digest field', () => {
  assert.throws(() => bindModule(Buffer.from('{}'), before, after));
  assert.throws(() => bindModule(Buffer.from('{' + digestField + ',' + digestField + '}'), before, after));
});
