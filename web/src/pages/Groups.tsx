import { useCallback, useEffect, useState } from 'react';
import { api, DeviceGroup, DeviceGroupAccess, GroupAccess, User, UserGroup } from '../api';
import Icon from '../components/Icon';
import Modal from '../components/Modal';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { Field, SelectField, SubmitButton } from '../components/Form';
import { Card, PageHeader } from '../components/Page';
import { useDeploymentMode } from '../context/DeploymentModeContext';
import { modeCopy } from '../deploymentMode';

type GroupKind = 'user' | 'device';

const KIND_META: Record<GroupKind, { title: string; unit: string }> = {
  user: { title: '使用者群組', unit: '成員' },
  device: { title: '設備群組', unit: '設備' },
};

export default function Groups() {
  const mode = useDeploymentMode();
  const [userGroups, setUserGroups] = useState<UserGroup[]>([]);
  const [deviceGroups, setDeviceGroups] = useState<DeviceGroup[]>([]);
  const [users, setUsers] = useState<User[]>([]);
  const [access, setAccess] = useState<GroupAccess[]>([]);
  const [deviceAccess, setDeviceAccess] = useState<DeviceGroupAccess[]>([]);
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);

  const [formKind, setFormKind] = useState<GroupKind | null>(null);
  const [saving, setSaving] = useState(false);
  const [gName, setGName] = useState('');
  const [gNote, setGNote] = useState('');
  const [gRegion, setGRegion] = useState('');

  const [fromGroup, setFromGroup] = useState('');
  const [toGroup, setToGroup] = useState('');

  // 設備群組存取權限表單
  const [dgaDeviceGroup, setDgaDeviceGroup] = useState('');
  const [dgaTargetType, setDgaTargetType] = useState<'user' | 'group'>('user');
  const [dgaTarget, setDgaTarget] = useState('');

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const [ugs, dgs, us, acc, dga] = await Promise.all([
        api.listUserGroups(), api.listDeviceGroups(), api.listUsers(), api.listGroupAccess(), api.listDeviceGroupAccess(),
      ]);
      setUserGroups(ugs);
      setDeviceGroups(dgs);
      setUsers(us.users);
      setAccess(acc);
      setDeviceAccess(dga);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得群組資料');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function run(fn: () => Promise<unknown>, fallback: string) {
    setActionError('');
    try {
      await fn();
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : fallback);
    }
  }

  function openForm(kind: GroupKind) {
    setFormKind(kind);
    setGName('');
    setGNote('');
    setGRegion('');
  }

  async function createGroup(e: React.FormEvent) {
    e.preventDefault();
    if (!formKind) return;
    setActionError('');
    setSaving(true);
    try {
      const body = { name: gName, note: gNote };
      if (formKind === 'user') {
        await api.createUserGroup(body);
      } else {
        await api.createDeviceGroup({ ...body, relay_region: gRegion });
      }
      setFormKind(null);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '建立群組失敗，請確認名稱未重複');
    } finally {
      setSaving(false);
    }
  }

  function removeGroup(kind: GroupKind, guid: string, name: string) {
    if (!confirm(`確定刪除${KIND_META[kind].title}「${name}」？群組內的${KIND_META[kind].unit}會變回未分組。`)) return;
    run(() => (kind === 'user' ? api.deleteUserGroup(guid) : api.deleteDeviceGroup(guid)), '刪除群組失敗');
  }

  async function addAccess(e: React.FormEvent) {
    e.preventDefault();
    if (!fromGroup || !toGroup) return;
    await run(
      () => api.addGroupAccess({ from_group_guid: fromGroup, to_group_guid: toGroup }),
      '新增跨群組存取規則失敗'
    );
    setFromGroup('');
    setToGroup('');
  }

  function removeAccess(a: GroupAccess) {
    if (!confirm(`確定移除「${a.from_group_name} → ${a.to_group_name}」的存取權限？`)) return;
    run(
      () => api.removeGroupAccess({ from_group_guid: a.from_group_guid, to_group_guid: a.to_group_guid }),
      '移除存取規則失敗'
    );
  }

  async function addDeviceAccess(e: React.FormEvent) {
    e.preventDefault();
    if (!dgaDeviceGroup || !dgaTarget) return;
    await run(
      () => api.addDeviceGroupAccess({
        device_group_guid: dgaDeviceGroup,
        target_type: dgaTargetType,
        target_guid: dgaTarget,
      }),
      '新增設備群組存取規則失敗'
    );
    setDgaDeviceGroup('');
    setDgaTarget('');
  }

  function removeDeviceAccess(a: DeviceGroupAccess) {
    if (!confirm(`確定移除設備群組「${a.device_group_name}」對「${a.target_name}」的存取權限？`)) return;
    run(
      () => api.removeDeviceGroupAccess({
        device_group_guid: a.device_group_guid,
        target_type: a.target_type,
        target_guid: a.target_guid,
      }),
      '移除設備群組存取規則失敗'
    );
  }

  function groupTable(kind: GroupKind, rows: Array<UserGroup | DeviceGroup>) {
    const meta = KIND_META[kind];
    return (
      <div className="table-wrap">
        <table className="table">
          <caption className="sr-only">{meta.title}列表</caption>
          <thead>
            <tr>
              <th scope="col">名稱</th>
              <th scope="col">{meta.unit}數</th>
              {kind === 'device' && <th scope="col">中繼區域</th>}
              <th scope="col">備註</th>
              <th scope="col" className="table__actions">操作</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((g) => (
              <tr key={g.guid}>
                <td>{g.name}</td>
                <td className="table__num">
                  {'member_count' in g ? g.member_count : g.device_count}
                </td>
                {kind === 'device' && (
                  <td className="text-muted">{'relay_region' in g && g.relay_region ? g.relay_region : <span>自動</span>}</td>
                )}
                <td className="text-muted">{g.note || '—'}</td>
                <td className="table__actions">
                  <button
                    type="button"
                    className="btn btn--sm btn--danger"
                    onClick={() => removeGroup(kind, g.guid, g.name)}
                  >
                    <Icon name="trash" size={14} />刪除
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    );
  }

  return (
    <>
      <PageHeader
        title="群組與跨群組存取"
        description={modeCopy[mode].acl}
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}

      <div className="stack">
        <Card
          title="使用者群組"
          flush
          actions={
            <button type="button" className="btn btn--sm" onClick={() => openForm('user')}>
              <Icon name="plus" size={14} />新增群組
            </button>
          }
        >
          <AsyncSection
            loading={loading}
            error={error}
            isEmpty={userGroups.length === 0}
            onRetry={load}
            skeletonRows={3}
            empty={
              <EmptyState
                icon="users"
                title="尚未建立使用者群組"
                description="建立群組後可在「使用者」頁面指派成員，並用於設定跨群組存取。"
                action={
                  <button type="button" className="btn btn--primary" onClick={() => openForm('user')}>
                    <Icon name="plus" size={16} />新增使用者群組
                  </button>
                }
              />
            }
          >
            {groupTable('user', userGroups)}
          </AsyncSection>
        </Card>

        <Card
          title="設備群組"
          flush
          actions={
            <button type="button" className="btn btn--sm" onClick={() => openForm('device')}>
              <Icon name="plus" size={14} />新增群組
            </button>
          }
        >
          <AsyncSection
            loading={loading}
            error={error}
            isEmpty={deviceGroups.length === 0}
            onRetry={load}
            skeletonRows={3}
            empty={
              <EmptyState
                icon="monitor"
                title="尚未建立設備群組"
                description="建立群組後可在「設備」頁面把設備歸類，方便依部門或用途管理。"
                action={
                  <button type="button" className="btn btn--primary" onClick={() => openForm('device')}>
                    <Icon name="plus" size={16} />新增設備群組
                  </button>
                }
              />
            }
          >
            {groupTable('device', deviceGroups)}
          </AsyncSection>
        </Card>

        <Card
          title="跨群組存取控制"
          description="設定「來源群組」對「目標群組」成員設備的存取規則。"
        >
          {userGroups.length < 2 ? (
            <Alert tone="info">至少需要 2 個使用者群組才能設定跨群組存取。</Alert>
          ) : (
            <form className="row" onSubmit={addAccess} style={{ marginBottom: 'var(--space-4)' }}>
              <SelectField
                label="來源群組"
                compact
                value={fromGroup}
                onChange={(e) => setFromGroup(e.target.value)}
              >
                <option value="">選擇來源群組…</option>
                {userGroups.map((g) => <option key={g.guid} value={g.guid}>{g.name}</option>)}
              </SelectField>
              <span aria-hidden="true" className="text-muted">→</span>
              <SelectField
                label="目標群組"
                compact
                value={toGroup}
                onChange={(e) => setToGroup(e.target.value)}
              >
                <option value="">選擇目標群組…</option>
                {userGroups.map((g) => <option key={g.guid} value={g.guid}>{g.name}</option>)}
              </SelectField>
              <button type="submit" className="btn btn--primary btn--sm" disabled={!fromGroup || !toGroup}>
                <Icon name="plus" size={14} />新增規則
              </button>
            </form>
          )}

          {access.length === 0 ? (
            <p className="text-muted text-sm">尚未設定任何跨群組存取規則。</p>
          ) : (
            <div className="table-wrap">
              <table className="table">
                <caption className="sr-only">跨群組存取規則</caption>
                <thead>
                  <tr>
                    <th scope="col">來源群組</th>
                    <th scope="col">目標群組</th>
                    <th scope="col" className="table__actions">操作</th>
                  </tr>
                </thead>
                <tbody>
                  {access.map((a) => (
                    <tr key={a.id}>
                      <td>{a.from_group_name}</td>
                      <td>{a.to_group_name}</td>
                      <td className="table__actions">
                        <button type="button" className="btn btn--sm btn--danger" onClick={() => removeAccess(a)}>
                          <Icon name="trash" size={14} />移除
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Card>

        <Card
          title="設備群組存取權限"
          description="可為指定使用者或使用者群組設定規則。設備群組與跨群組規則可同時使用。"
        >
          {deviceGroups.length === 0 ? (
            <Alert tone="info">尚未建立設備群組，無法設定設備群組存取權限。</Alert>
          ) : (
            <form className="row" onSubmit={addDeviceAccess} style={{ marginBottom: 'var(--space-4)' }}>
              <SelectField
                label="設備群組"
                compact
                value={dgaDeviceGroup}
                onChange={(e) => setDgaDeviceGroup(e.target.value)}
              >
                <option value="">選擇設備群組…</option>
                {deviceGroups.map((g) => <option key={g.guid} value={g.guid}>{g.name}</option>)}
              </SelectField>
              <SelectField
                label="授權對象類型"
                compact
                value={dgaTargetType}
                onChange={(e) => setDgaTargetType(e.target.value as 'user' | 'group')}
              >
                <option value="user">使用者</option>
                <option value="group">使用者群組</option>
              </SelectField>
              <SelectField
                label="授權對象"
                compact
                value={dgaTarget}
                onChange={(e) => setDgaTarget(e.target.value)}
              >
                <option value="">選擇對象…</option>
                {dgaTargetType === 'user'
                  ? users.map((u) => <option key={u.guid} value={u.guid}>{u.name}</option>)
                  : userGroups.map((g) => <option key={g.guid} value={g.guid}>{g.name}</option>)}
              </SelectField>
              <button type="submit" className="btn btn--primary btn--sm" disabled={!dgaDeviceGroup || !dgaTarget}>
                <Icon name="plus" size={14} />新增規則
              </button>
            </form>
          )}

          {deviceAccess.length === 0 ? (
            <p className="text-muted text-sm">尚未設定任何設備群組存取規則。</p>
          ) : (
            <div className="table-wrap">
              <table className="table">
                <caption className="sr-only">設備群組存取規則</caption>
                <thead>
                  <tr>
                    <th scope="col">設備群組</th>
                    <th scope="col">授權對象</th>
                    <th scope="col" className="table__actions">操作</th>
                  </tr>
                </thead>
                <tbody>
                  {deviceAccess.map((a) => (
                    <tr key={a.id}>
                      <td>{a.device_group_name}</td>
                      <td>{a.target_name}{a.target_type === 'group' ? '（群組）' : ''}</td>
                      <td className="table__actions">
                        <button type="button" className="btn btn--sm btn--danger" onClick={() => removeDeviceAccess(a)}>
                          <Icon name="trash" size={14} />移除
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Card>
      </div>

      {formKind && (
        <Modal
          title={`新增${KIND_META[formKind].title}`}
          onClose={() => setFormKind(null)}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setFormKind(null)}>取消</button>
              <SubmitButton loading={saving} form="group-form" loadingText="建立中…">建立</SubmitButton>
            </>
          }
        >
          <form id="group-form" className="stack" onSubmit={createGroup}>
            <Field label="群組名稱" value={gName} onChange={(e) => setGName(e.target.value)} required />
            {formKind === 'device' && (
              <Field
                label="中繼區域"
                value={gRegion}
                onChange={(e) => setGRegion(e.target.value)}
                placeholder="TW / JP / US"
                hint={`選填，可用 ISO 國碼或區域標籤。${modeCopy[mode].groupRelay}`}
                mono
              />
            )}
            <Field
              label="備註"
              value={gNote}
              onChange={(e) => setGNote(e.target.value)}
              hint="選填。用來說明這個群組的用途，例如所屬部門。"
            />
          </form>
        </Modal>
      )}
    </>
  );
}
