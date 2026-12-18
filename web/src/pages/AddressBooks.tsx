import { useCallback, useEffect, useState } from 'react';
import { api, getIsAdmin, getPerms, type AbPeer, type AbTag, type Device } from '../api';
import Icon from '../components/Icon';
import {
  ContentDialog, ShareDialog, TrashDialog, type AbPermission, type AbProfile,
} from '../components/AbDialogs';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { Field } from '../components/Form';
import Modal from '../components/Modal';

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
  const [editBook, setEditBook] = useState<{ guid?: string; name: string } | null>(null);
  const [importBook, setImportBook] = useState<AbProfile | null>(null);
  const [devices, setDevices] = useState<Device[]>([]);
  const [selected, setSelected] = useState<string[]>([]);
  const [saving, setSaving] = useState(false);
  const [importResult, setImportResult] = useState('');
  const isAdmin = getIsAdmin();
  const permissions = getPerms();
  const canEdit = isAdmin || permissions.includes('ab:edit');
  const canImport = canEdit && (isAdmin || permissions.includes('devices:list'));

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
    if (!confirm('確定移除這筆通訊錄共享權限？這不會變更設備的連線權限。')) return;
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

  async function saveBook() {
    if (!editBook || saving) return;
    setSaving(true);
    try {
      await guard(async () => {
        if (editBook.guid) await api.renameSharedBook(editBook.guid, editBook.name.trim());
        else await api.createSharedBook(editBook.name.trim());
        setEditBook(null);
        await load();
      }, '儲存通訊錄失敗');
    } finally {
      setSaving(false);
    }
  }

  async function deleteBook(book: AbProfile) {
    if (!confirm(`確定刪除共用通訊錄「${book.name}」及其內容？`)) return;
    await guard(async () => {
      await api.deleteSharedBook(book.guid);
      await load();
    }, '刪除通訊錄失敗');
  }

  async function openImport(book: AbProfile) {
    await guard(async () => {
      const { devices: available } = await api.listDevices();
      setDevices(available);
      setSelected([]);
      setImportResult('');
      setImportBook(book);
    }, '載入設備清單失敗');
  }

  async function applyImport() {
    if (!importBook || saving || selected.length === 0) return;
    setSaving(true);
    try {
      await guard(async () => {
        const result = await api.importSharedBookDevices(importBook.guid, selected);
        setImportResult(`已匯入 ${result.imported} 台，略過 ${result.skipped} 台既有設備。`);
        setImportBook(null);
      }, '匯入設備失敗');
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      <PageHeader
        title="通訊錄"
        description="共享權限只決定誰能存取通訊錄，不會授予或撤銷設備的連線權限。"
        actions={
          <span className="btn-group">
            {canEdit && <button type="button" className="btn btn--primary" onClick={() => setEditBook({ name: '' })}>
              <Icon name="plus" size={16} />新增共用通訊錄
            </button>}
            <button type="button" className="btn" onClick={load} disabled={loading}>
              <Icon name="refresh" size={16} />重新整理
            </button>
          </span>
        }
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}
      {importResult && <p role="status">{importResult}</p>}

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
                        {canImport && p.is_named_shared && <button type="button" className="btn btn--sm" onClick={() => openImport(p)}>匯入設備</button>}
                        {canEdit && p.is_named_shared && <>
                          <button type="button" className="btn btn--sm" onClick={() => setEditBook({ guid: p.guid, name: p.name })}>重新命名</button>
                          <button type="button" className="btn btn--sm" onClick={() => deleteBook(p)}>刪除</button>
                        </>}
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </AsyncSection>
      </Card>

      {editBook && <Modal title={editBook.guid ? '重新命名共用通訊錄' : '新增共用通訊錄'} onClose={() => !saving && setEditBook(null)}>
        <form className="stack" onSubmit={(event) => { event.preventDefault(); void saveBook(); }}>
          <Field label="名稱" maxLength={128} required value={editBook.name} onChange={(event) => setEditBook({ ...editBook, name: event.target.value })} />
          <button className="btn btn--primary" type="submit" disabled={saving || !editBook.name.trim()}>儲存</button>
        </form>
      </Modal>}

      {importBook && <Modal title={`匯入設備到 ${importBook.name}`} onClose={() => !saving && setImportBook(null)}>
        <div className="stack" style={{ maxHeight: '50vh', overflowY: 'auto' }}>
          {devices.length === 0 && <p>沒有可匯入的設備。</p>}
          {devices.map((device) => <label className="row" key={device.guid}>
            <input type="checkbox" checked={selected.includes(device.guid)} disabled={saving || (selected.length >= 200 && !selected.includes(device.guid))}
              onChange={(event) => setSelected((ids) => event.target.checked ? [...ids, device.guid] : ids.filter((id) => id !== device.guid))} />
            {device.name}（{device.guid}）
          </label>)}
        </div>
        <button className="btn btn--primary" type="button" onClick={applyImport} disabled={saving || selected.length === 0}>匯入 {selected.length} 台設備</button>
      </Modal>}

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
