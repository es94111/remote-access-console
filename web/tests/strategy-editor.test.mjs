import assert from 'node:assert/strict';
import test from 'node:test';
import { fallbackCatalog, indexStrategyOptions } from '../src/strategy/catalog.ts';
import { fieldError, formValue, parseSettings, serializeSettings, setFormValue, validateSettings } from '../src/strategy/editor.ts';

const options = indexStrategyOptions(fallbackCatalog);

test('form serialization round-trips settings and retains unchanged raw values', () => {
  const source = JSON.stringify({ 'enable-audio': false, 'auto-disconnect-timeout': 10, 'id-whitelist': 'office*' });
  const parsed = parseSettings(source);
  assert.ok('entries' in parsed);
  assert.deepEqual(JSON.parse(serializeSettings(parsed.entries)), JSON.parse(source));
  assert.deepEqual(validateSettings(parsed.entries, parsed.entries, options), new Map());
});

test('form changes preserve unknown historical settings and stored aliases', () => {
  const parsed = parseSettings('{"old-setting":{"keep":[1,2]},"allow-clipboard":"N"}');
  assert.ok('entries' in parsed);
  const entries = setFormValue(parsed.entries, 'enable-audio', formValue(options.get('enable-audio'), false));
  assert.deepEqual(validateSettings(entries, parsed.entries, options), new Map());
  const saved = JSON.parse(serializeSettings(entries));
  assert.deepEqual(saved, { 'old-setting': { keep: [1, 2] }, 'allow-clipboard': 'N', 'enable-audio': false });
  assert.equal('enable-clipboard' in saved, false);
});

test('typed controls reject invalid values and allow clearing a field', () => {
  const timeout = options.get('auto-disconnect-timeout');
  for (const value of [-1, 65536, 1.5, '1e2', '']) {
    assert.ok(fieldError(timeout, formValue(timeout, String(value))));
  }
  const whitelist = options.get('id-whitelist');
  for (const value of ['office,,desk', 'desk one', 'office;desk']) {
    assert.ok(fieldError(whitelist, formValue(whitelist, value)));
  }
  assert.equal(fieldError(whitelist, formValue(whitelist, 'office*,desk?')), undefined);
});

test('enum choices accept only their advertised values', () => {
  const accessMode = options.get('access-mode');
  assert.equal(fieldError(accessMode, formValue(accessMode, 'full')), undefined);
  assert.ok(fieldError(accessMode, formValue(accessMode, 'admin')));
});

test('IP whitelist accepts IPv4, IPv6, CIDR and empty reset values, and rejects malformed entries', () => {
  const whitelist = options.get('whitelist');
  for (const value of ['', ',', '192.168.1.1', '192.168.1.0/24', '2001:db8::1', '2001:db8::/32', '::ffff:192.0.2.1/96']) {
    assert.equal(fieldError(whitelist, formValue(whitelist, value)), undefined, value);
  }
  for (const value of ['192.168.1.256', '192.168.1.1/33', '192.168.1.1,,10.0.0.1', '2001:::1', '2001:db8::/129', '10.1.1.1/24/12', '10.0.0.1;10.0.0.2', ' ']) {
    assert.ok(fieldError(whitelist, formValue(whitelist, value)), value);
  }
});

test('new managed-only controls accept typed boolean values', () => {
  for (const key of ['allow-numeric-one-time-password', 'allow-only-conn-window-open']) {
    const option = options.get(key);
    assert.equal(fieldError(option, formValue(option, true)), undefined);
    assert.ok(fieldError(option, formValue(option, 'yes')));
  }
});

test('number validation enforces the auto-disconnect timeout range', () => {
  const timeout = options.get('auto-disconnect-timeout');
  assert.equal(fieldError(timeout, formValue(timeout, '65535')), undefined);
  assert.match(fieldError(timeout, formValue(timeout, '65536')), /分鐘/);
});
