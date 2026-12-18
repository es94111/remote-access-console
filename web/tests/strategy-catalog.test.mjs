import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  indexStrategyOptions,
  loadStrategyCatalog,
  parseStrategyCatalog,
  STRATEGY_CATALOG_SNAPSHOT_VERSION,
} from '../src/strategy/catalog.ts';
import snapshot from '../src/strategy/catalog.v2.json' with { type: 'json' };
import legacySnapshot from '../src/strategy/catalog.v1.json' with { type: 'json' };
import { readStrategyKeys, strategyKeyLabels } from '../src/strategyList.ts';

function rustStringList(text) {
  return [...text.matchAll(/"([^"]+)"/g)].map(([, value]) => value);
}

function readBackendCatalog() {
  const rust = readFileSync(new URL('../../api/src/routes/strategy_catalog.rs', import.meta.url), 'utf8');
  const version = Number(rust.match(/const VERSION: u32 = (\d+);/)[1]);
  const minClientVersion = rust.match(/const MIN_CLIENT_VERSION: &str = "([^"]+)";/)[1];
  const declarations = rust.split('const OPTIONS: &[OptionSpec] = &[')[1].split(/\n\];/)[0]
    .replace(/^\s*\/\/.*$/gm, '');
  const togglePattern = /toggle\(\s*"([^"]+)"\s*,\s*&\[([^\]]*)\]\s*,\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,\s*(true|false)\s*\),/g;
  const toggleSensitive = rust.match(/const fn toggle\([\s\S]*?sensitive: (true|false),/)[1] === 'true';
  const entries = [
    ...[...declarations.matchAll(togglePattern)].map((match) => ({ index: match.index, toggle: match })),
    ...[...declarations.matchAll(/OptionSpec\s*\{([\s\S]*?)\n\s*\},/g)].map((match) => ({ index: match.index, spec: match[1] })),
  ].sort((left, right) => left.index - right.index);
  const options = entries.map(({ toggle, spec }) => {
    if (toggle) {
      const [, key, aliases, label, category, description, defaultValue] = toggle;
      return {
        key, aliases: rustStringList(aliases), label, category, description,
        min_client_version: minClientVersion, sensitive: toggleSensitive,
        type: 'bool', default: defaultValue === 'true',
      };
    }
    const get = (name) => spec.match(new RegExp(`\\b${name}: "([^"]+)"`))?.[1];
    const base = {
      key: get('key'), aliases: rustStringList(spec.match(/aliases: &\[([^\]]*)\]/)[1]),
      label: get('label'), category: get('category'), description: get('description'),
      min_client_version: minClientVersion, sensitive: /sensitive: true/.test(spec),
    };
    if (/rule: Rule::Enum/.test(spec)) {
      const choices = rustStringList(spec.match(/choices: &\[([^\]]*)\]/)[1]);
      return { ...base, type: 'enum', choices, default: get('default') };
    }
    if (/rule: Rule::Number/.test(spec)) {
      const rule = spec.match(/Rule::Number\s*\{\s*min:\s*(\d+),\s*max:\s*(\d+),\s*default:\s*(\d+),\s*unit:\s*"([^"]+)"/);
      assert.ok(rule, `unparsed number rule for ${base.key}`);
      return { ...base, type: 'number', min: Number(rule[1]), max: Number(rule[2]), default: Number(rule[3]), unit: rule[4] };
    }
    if (/rule: Rule::IdWhitelist/.test(spec)) return { ...base, type: 'string', default: '', format: 'id-whitelist' };
    if (/rule: Rule::IpWhitelist/.test(spec)) return { ...base, type: 'string', default: ',', format: 'ip-whitelist' };
    assert.fail(`unrecognized backend option rule for ${base.key}`);
  });
  return { version, options };
}

test('the v2 fallback snapshot mirrors every backend option and its metadata', () => {
  assert.deepEqual(snapshot, readBackendCatalog());
  assert.equal(snapshot.version, STRATEGY_CATALOG_SNAPSHOT_VERSION);
});

test('v2 contains 25 canonical keys, independent of its eight historical aliases', () => {
  const catalog = parseStrategyCatalog(snapshot);
  assert.ok(catalog);
  assert.equal(catalog.version, 2);
  assert.equal(catalog.options.length, 25);
  const canonical = catalog.options.map(({ key }) => key);
  const aliases = catalog.options.flatMap(({ aliases }) => aliases);
  assert.equal(new Set(canonical).size, 25);
  assert.equal(aliases.length, 8);
  assert.equal(new Set([...canonical, ...aliases]).size, 33);
  assert.ok(['access-mode', 'approve-mode', 'verification-method', 'temporary-password-length', 'enable-lan-discovery', 'allow-numeric-one-time-password', 'allow-only-conn-window-open', 'whitelist'].every((key) => canonical.includes(key)));
  assert.deepEqual(new Set(catalog.options.map(({ category }) => category)), new Set(['permissions', 'session', 'security', 'network']));
  assert.deepEqual(new Set(catalog.options.map(({ type }) => type)), new Set(['bool', 'enum', 'number', 'string']));
  assert.deepEqual(catalog.options.filter(({ sensitive }) => !sensitive).map(({ key }) => key), ['auto-disconnect-timeout']);
  assert.equal(legacySnapshot.version, 1);
  assert.equal(legacySnapshot.options.length, 17);
});

test('validator rejects duplicate names, unknown discriminants, and invalid option metadata', () => {
  const invalid = [
    { version: 0, options: snapshot.options },
    { version: '2', options: snapshot.options },
    { version: 2, options: [] },
  ];
  for (const change of [
    (options) => options.push(options[0]),
    (options) => options[0].aliases.push(options[1].key),
    (options) => options[0].aliases.push('allow-clipboard'),
    (options) => options[1].aliases.push('allow-clipboard'),
    (options) => options[0].category = 'unknown',
    (options) => options[0].type = 'unsupported',
    (options) => options[0].default = 'Y',
    (options) => options[0].min_client_version = '',
    (options) => delete options[0].sensitive,
    (options) => options[0].sensitive = 'true',
    (options) => options.find(({ type }) => type === 'number').max = 1,
    (options) => options.find(({ type }) => type === 'number').unit = 'seconds',
    (options) => options.find(({ type }) => type === 'string').format = 'unsupported',
    (options) => options.find(({ type }) => type === 'enum').choices.push(options.find(({ type }) => type === 'enum').choices[0]),
    (options) => options.find(({ type }) => type === 'enum').default = 'unknown',
  ]) {
    const candidate = structuredClone(snapshot);
    change(candidate.options);
    invalid.push(candidate);
  }
  for (const candidate of invalid) assert.equal(parseStrategyCatalog(candidate), null);
});

test('valid API metadata wins at the same or a different version; aliases retain original stored keys', async () => {
  for (const version of [1, 2]) {
    const candidate = structuredClone(snapshot);
    candidate.version = version;
    candidate.options.find(({ key }) => key === 'enable-clipboard').label = '伺服器剪貼簿標籤';
    const state = await loadStrategyCatalog(async () => candidate);
    assert.equal(state.source, 'api');
    assert.equal(state.catalog.version, version);
    const index = indexStrategyOptions(state.catalog);
    assert.equal(index.get('allow-clipboard'), index.get('enable-clipboard'));
    const labels = new Map([...index].map(([key, option]) => [key, option.label]));
    const keys = readStrategyKeys('{"allow-clipboard":true,"old-unknown":"not displayed"}');
    assert.deepEqual(strategyKeyLabels(keys, labels), [
      { key: 'allow-clipboard', label: '伺服器剪貼簿標籤' }, { key: 'old-unknown', label: 'old-unknown' },
    ]);
  }
});

test('legacy, malformed, incompatible and unavailable responses use the validated v2 fallback', async () => {
  for (const [fetch, reason, apiVersion] of [
    [async () => ({ options: [{ key: 'enable-clipboard', label: '舊標籤', type: 'bool' }] }), 'legacy', undefined],
    [async () => null, 'invalid', undefined],
    [async () => ({ version: 2, options: [{ type: 'enum' }] }), 'invalid', 2],
    [async () => { throw new Error('HTTP 404'); }, 'unavailable', undefined],
  ]) {
    const state = await loadStrategyCatalog(fetch);
    assert.equal(state.source, 'fallback');
    assert.equal(state.reason, reason);
    assert.equal(state.apiVersion, apiVersion);
    assert.deepEqual(state.catalog, snapshot);
  }
});
