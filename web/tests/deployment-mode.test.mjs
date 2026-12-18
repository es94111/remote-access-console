import assert from 'node:assert/strict';
import test from 'node:test';
import { modeCopy, readDeploymentMode } from '../src/deploymentMode.ts';

test('Lite explicitly limits ACL to visibility and does not claim synchronization or enforcement', () => {
  const copy = modeCopy[readDeploymentMode('lite')];
  assert.equal(copy.badge, 'Lite（一般）');
  assert.match(copy.acl, /可見的設備清單.*不具連線層強制力/);
  assert.match(copy.strategies, /不會將策略同步到用戶端/);
  assert.match(copy.controlRoles, /不會限制實際連線/);
});

test('Managed describes enforcement and synchronization only for deployed controlled devices', () => {
  const copy = modeCopy[readDeploymentMode('managed')];
  assert.equal(copy.badge, 'Managed（API 已設定）');
  assert.match(copy.acl, /受管核心已正確接通.*已部署的受控端.*檢查存取規則/);
  assert.match(copy.strategies, /同步至已部署的受控端/);
  assert.match(copy.controlRoles, /受管核心已正確接通.*已部署的受控端.*會套用控制角色/);
  assert.match(copy.relay, /未指定中繼.*選擇可用的中繼/);
  assert.match(copy.groupRelay, /建立受管工作階段時未指定中繼.*優先.*無可用中繼時.*其他區域/);
  assert.match(modeCopy.lite.relay, /建立連線時由開源核心處理中繼選擇/);
  assert.match(modeCopy.lite.groupRelay, /管理台的區域規則.*產生用戶端設定時.*不會介入開源核心/);
  assert.doesNotMatch(Object.values(copy).join(' '), /需\s*Pro|僅儲存|只保存/);
});

test('missing or unsupported mode data never implies Lite, Managed, or Compat is active', () => {
  for (const mode of [undefined, null, {}, false, 'compat', 'unknown', 'future']) {
    assert.equal(readDeploymentMode(mode), 'unknown');
  }
  assert.equal(modeCopy.unknown.badge, '模式未確認');
  assert.match(modeCopy.unknown.acl, /無法判定/);
  assert.equal(modeCopy.loading.badge, '模式確認中…');
});
