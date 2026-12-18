import assert from 'node:assert/strict';
import test from 'node:test';
import { matchesStrategyKey, readStrategyKeys, strategyKeyLabels } from '../src/strategyList.ts';

test('summary uses only stored top-level keys, with labels when supplied', () => {
  const keys = readStrategyKeys('{"enable-audio":false,"id-whitelist":["secret-id"],"custom":{"nested-key":"private"},"auto-disconnect-timeout":15}');
  assert.deepEqual(keys, ['enable-audio', 'id-whitelist', 'custom', 'auto-disconnect-timeout']);
  assert.deepEqual(strategyKeyLabels(keys, new Map([['enable-audio', '啟用音訊'], ['custom', ' ']])).slice(0, 3), [
    { key: 'enable-audio', label: '啟用音訊' },
    { key: 'id-whitelist', label: 'id-whitelist' },
    { key: 'custom', label: 'custom' },
  ]);
});

test('search matches all keys case-insensitively, including keys after the preview, but never values', () => {
  const keys = readStrategyKeys('{"first":1,"second":2,"third":3,"enable-Audio":"secret-value","custom":{"nested-key":true}}');
  assert.equal(matchesStrategyKey(keys, ' AUDIO '), true);
  assert.equal(matchesStrategyKey(keys, 'secret-value'), false);
  assert.equal(matchesStrategyKey(keys, 'nested-key'), false);
  assert.equal(matchesStrategyKey(keys, '   '), true);
});

test('empty and unreadable settings stay distinct without breaking the list', () => {
  assert.deepEqual(readStrategyKeys('{}'), []);
  for (const settings of ['', 'broken-json', 'null', 'false', '"text"', '["not-a-key"]']) {
    assert.equal(readStrategyKeys(settings), null);
  }
  assert.equal(matchesStrategyKey([], 'audio'), false);
  assert.equal(matchesStrategyKey(null, 'audio'), false);
  assert.equal(matchesStrategyKey(null, ''), true);
});
