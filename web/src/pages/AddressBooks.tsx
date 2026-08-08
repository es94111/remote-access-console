import { useCallback, useEffect, useState } from 'react';
import { api, AbPeer, AbTag } from '../api';
import Icon from '../components/Icon';
import {
  ContentDialog, ShareDialog, TrashDialog, type AbPermission, type AbProfile,
} from '../components/AbDialogs';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { Card, PageHeader, StatusBadge } from '../components/Page';

export default function AddressBooks() {
  const [profiles, setProfiles] = useState<AbProfile[]>([]);
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);

  const [permAb, setPermAb] = useState<AbProfile | null>(null);
  const [perms, setPerms] = useState<AbPermission[]>([]);
  const [contentAb, setContentAb] = useState<AbProfile | null>(null);
  const [tags, setTags] = useState<AbTag[]>([]);
  const [peers, setPeers] = useState<AbPeer[]>([]);
  const [trashAb, setTrashAb] = useState<AbProfile | null>(null);
  const [trash, setTrash] = useState<AbPeer[]>([]);

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      setProfiles(await api.listAbProfiles());
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得通訊錄清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function guard(fn: () => Promise<void>, fallback: string) {
    setActionError('');
    try {
      await fn();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : fallback);
    }
  }

  async function openPerms(p: AbProfile) {
    setPermAb(p);
    setPerms([]);
    await guard(async () => setPerms(await api.listAbPermissions(p.guid)), '載入共享權限失敗');
  }

  async function openContent(p: AbProfile) {
    setContentAb(p);
    setTags([]);
    setPeers([]);
    await guard(async () => {
      const [t, pe] = await Promise.all([api.listTags(p.guid), api.listPeers(p.guid)]);
      setTags(t.tags);
      setPeers(pe.peers);
    }, '載入通訊錄內容失敗');
  }

  const addShare = (body: { share_type: string; target: string; perm: string }) =>
    guard(async () => {
      if (!permAb) return;
      await api.shareAb(permAb.guid, body);
      setPerms(await api.listAbPermissions(permAb.guid));
    }, '新增共享失敗');

  const removeShare = (p: AbPermission) => {
    if (!permAb) return;
    if (!confirm('確定移除這筆共享權限？對方將立即失去存取權。')) return;
    guard(async () => {
      await api.unshareAb(permAb.guid, {
        share_type: p.share_type, target: p.target_name || '', perm: p.perm,
      });
      setPerms(await api.listAbPermissions(permAb.guid));
    }, '移除共享失敗');
  };

  const addTag = (name: string) =>
    guard(async () => {
      if (!contentAb) return;
      await api.addTag(contentAb.guid, { name });
      setTags((await api.listTags(contentAb.guid)).tags);
    }, '新增標籤失敗');

  const removeTag = (t: AbTag) =>
    guard(async () => {
      if (!contentAb) return;
      await api.deleteTag(contentAb.guid, { name: t.name });
      setTags((await api.listTags(contentAb.guid)).tags);
    }, '刪除標籤失敗');

  const addPeer = (peer: AbPeer) =>
    guard(async () => {
      if (!contentAb) return;
      await api.addPeer(contentAb.guid, peer);
      setPeers((await api.listPeers(contentAb.guid)).peers);
    }, '新增聯絡人失敗');

  const removePeer = (p: AbPeer) => {
    if (!contentAb) return;
    if (!confirm(`確定從通訊錄刪除聯絡人「${p.alias || p.peer_id}」？`)) return;
    guard(async () => {
      await api.deletePeer(contentAb.guid, { peer_id: p.peer_id });
      setPeers((await api.listPeers(contentAb.guid)).peers);
    }, '刪除聯絡人失敗');
  };

  async function openTrash(p: AbProfile) {
    setTrashAb(p);
    setTrash([]);
    await guard(async () => setTrash((await api.listTrash(p.guid)).peers), '載入回收站失敗');
  }

  const restorePeer = (p: AbPeer) => {
    if (!trashAb) return;
    guard(async () => {
      await api.restorePeer(trashAb.guid, p.peer_id);
      setTrash((await api.listTrash(trashAb.guid)).peers);
      if (contentAb?.guid === trashAb.guid) setPeers((await api.listPeers(trashAb.guid)).peers);
    }, '還原聯絡人失敗');
  };

  const purgePeer = (p: AbPeer) => {
    if (!trashAb) return;
    if (!confirm(`確定永久刪除「${p.alias || p.peer_id}」？此操作無法復原。`)) return;
    guard(async () => {
      await api.purgePeer(trashAb.guid, p.peer_id);
      setTrash((await api.listTrash(trashAb.guid)).peers);
    }, '永久刪除聯絡人失敗');
  };

  return (
    <>
      <PageHeader
        title="通訊錄"
        description="檢視伺服器上的通訊錄，管理其中的聯絡人、標籤與共享權限。"
        actions={
          <button type="button" className="btn" onClick={load} disabled={loading}>
            <Icon name="refresh" size={16} />重新整理
          </button>
        }
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}

      <Card flush>
        <AsyncSection
          loading={loading}
          error={error}
          isEmpty={profiles.length === 0}
          onRetry={load}
          empty={
            <EmptyState
              icon="book"
              title="尚無通訊錄"
              description="使用者在 RustDesk 用戶端建立通訊錄後，會自動同步到這裡。"
            />
          }
        >
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">通訊錄列表</caption>
              <thead>
                <tr>
                  <th scope="col">名稱</th>
                  <th scope="col">GUID</th>
                  <th scope="col">擁有者</th>
                  <th scope="col">型態</th>
                  <th scope="col" className="table__actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {profiles.map((p) => (
                  <tr key={p.guid}>
                    <td>{p.name}</td>
                    <td className="table__id">{p.guid}</td>
                    <td className="table__num">{p.owner_user_id ?? '—'}</td>
                    <td>
                      <StatusBadge tone={p.is_shared ? 'info' : 'neutral'} dot={false}>
                        {p.is_shared ? '共享' : '個人'}
                      </StatusBadge>
                    </td>
                    <td className="table__actions">
                      <span className="btn-group">
                        <button type="button" className="btn btn--sm" onClick={() => openContent(p)}>
                          <Icon name="book" size={14} />內容
                        </button>
                        <button type="button" className="btn btn--sm" onClick={() => openTrash(p)}>
                          <Icon name="trash" size={14} />回收站
                        </button>
                        <button type="button" className="btn btn--sm" onClick={() => openPerms(p)}>
                          <Icon name="users" size={14} />共享權限
                        </button>
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </AsyncSection>
      </Card>

      {permAb && (
        <ShareDialog
          profile={permAb}
          perms={perms}
          onAdd={addShare}
          onRemove={removeShare}
          onClose={() => setPermAb(null)}
        />
      )}

      {trashAb && (
        <TrashDialog
          profile={trashAb}
          peers={trash}
          onRestore={restorePeer}
          onPurge={purgePeer}
          onClose={() => setTrashAb(null)}
        />
      )}

      {contentAb && (
        <ContentDialog
          profile={contentAb}
          tags={tags}
          peers={peers}
          onAddTag={addTag}
          onRemoveTag={removeTag}
          onAddPeer={addPeer}
          onRemovePeer={removePeer}
          onClose={() => setContentAb(null)}
        />
      )}
    </>
  );
}
