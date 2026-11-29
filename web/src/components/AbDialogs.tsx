import { useState } from 'react';
import { AbPeer, AbTag, api } from '../api';
import Icon from './Icon';
import Modal from './Modal';
import { EmptyState } from './Feedback';
import { Field, SelectField } from './Form';

export interface AbProfile {
  guid: string;
  name: string;
  owner_user_id: number | null;
  is_shared: boolean;
  is_named_shared: boolean;
}

export interface AbPermission {
  share_type: string;
  perm: string;
  target_id: number | null;
  target_name: string | null;
}

const PERM_LABEL: Record<string, string> = { read: '唯讀', write: '讀寫', control: '完全控制' };

interface ShareDialogProps {
  profile: AbProfile;
  perms: AbPermission[];
  onAdd: (body: { share_type: string; target: string; perm: string }) => Promise<void>;
  onRemove: (p: AbPermission) => void;
  onClose: () => void;
}

export function ShareDialog({ profile, perms, onAdd, onRemove, onClose }: ShareDialogProps) {
  const [shareType, setShareType] = useState('user');
  const [target, setTarget] = useState('');
  const [perm, setPerm] = useState('read');
  const [busy, setBusy] = useState(false);
  const [abPassword, setAbPassword] = useState('');
  const [pwBusy, setPwBusy] = useState(false);
  const [pwMsg, setPwMsg] = useState('');

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      await onAdd({ share_type: shareType, target, perm });
      setTarget('');
    } finally {
      setBusy(false);
    }
  }

  async function savePassword(e: React.FormEvent) {
    e.preventDefault();
    setPwBusy(true);
    setPwMsg('');
    try {
      await api.setAbPassword(profile.guid, abPassword);
      setPwMsg('通訊錄級密碼已儲存');
      setAbPassword('');
    } catch (err) {
      setPwMsg(err instanceof Error ? err.message : '儲存密碼失敗');
    } finally {
      setPwBusy(false);
    }
  }

  return (
    <Modal
      title={`共享權限 — ${profile.name}`}
      description="設定哪些使用者可以存取這份通訊錄，以及可執行的操作層級。"
      size="lg"
      onClose={onClose}
      footer={<button type="button" className="btn" onClick={onClose}>關閉</button>}
    >
      <form className="stack" onSubmit={submit} style={{ marginBottom: 'var(--space-4)' }}>
        <div className="form-grid">
          <SelectField label="共享對象" value={shareType} onChange={(e) => setShareType(e.target.value)}>
            <option value="user">指定使用者</option>
            <option value="everyone">所有人</option>
          </SelectField>
          {shareType === 'user' && (
            <Field
              label="使用者 GUID"
              value={target}
              onChange={(e) => setTarget(e.target.value)}
              hint="可於「使用者」頁面取得。"
              mono
              required
            />
          )}
          <SelectField label="權限層級" value={perm} onChange={(e) => setPerm(e.target.value)}>
            <option value="read">唯讀</option>
            <option value="write">讀寫</option>
            <option value="control">完全控制</option>
          </SelectField>
        </div>
        <div className="form-actions">
          <button type="submit" className="btn btn--primary" disabled={busy}>
            {busy && <span className="btn__spinner" aria-hidden="true" />}
            {busy ? '新增中…' : '新增共享'}
          </button>
        </div>
      </form>

      <form className="stack" onSubmit={savePassword} style={{ marginBottom: 'var(--space-4)' }}>
        <div className="section__header"><h3 className="section__title">通訊錄級密碼</h3></div>
        <p className="text-muted text-sm">
          設定後，使用者從這份共享通訊錄連線時會自動套用此密碼；個別聯絡人可另設設備級密碼優先使用。留空並儲存可清除。
        </p>
        <div className="row">
          <Field
            label="通訊錄級密碼"
            type="password"
            value={abPassword}
            onChange={(e) => setAbPassword(e.target.value)}
            autoComplete="new-password"
            hint="選填。留空表示清除現有密碼。"
          />
          <div className="form-actions">
            <button type="submit" className="btn btn--sm" disabled={pwBusy}>
              {pwBusy ? '儲存中…' : '儲存密碼'}
            </button>
          </div>
        </div>
        {pwMsg && <p className="text-sm">{pwMsg}</p>}
      </form>

      {perms.length === 0 ? (
        <EmptyState icon="users" title="尚未共享給任何人" description="這份通訊錄目前僅擁有者可見。" />
      ) : (
        <div className="table-wrap">
          <table className="table">
            <caption className="sr-only">通訊錄共享對象列表</caption>
            <thead>
              <tr>
                <th scope="col">對象</th>
                <th scope="col">型態</th>
                <th scope="col">權限</th>
                <th scope="col" className="table__actions">操作</th>
              </tr>
            </thead>
            <tbody>
              {perms.map((p, i) => (
                <tr key={`${p.share_type}-${p.target_id ?? p.target_name ?? i}`}>
                  <td>{p.share_type === 'everyone' ? '所有人' : (p.target_name || p.target_id || '—')}</td>
                  <td>{p.share_type === 'everyone' ? '全域' : '使用者'}</td>
                  <td>{PERM_LABEL[p.perm] ?? p.perm}</td>
                  <td className="table__actions">
                    <button type="button" className="btn btn--sm btn--danger" onClick={() => onRemove(p)}>
                      <Icon name="trash" size={14} />移除
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Modal>
  );
}

interface ContentDialogProps {
  profile: AbProfile;
  tags: AbTag[];
  peers: AbPeer[];
  onAddTag: (name: string) => Promise<void>;
  onRemoveTag: (t: AbTag) => void;
  onAddPeer: (peer: AbPeer) => Promise<void>;
  onRemovePeer: (p: AbPeer) => void;
  onClose: () => void;
}

const EMPTY_PEER: AbPeer = { peer_id: '', alias: '', username: '', hostname: '', platform: '', tags: [], password: '', note: '' };

export function ContentDialog({
  profile, tags, peers, onAddTag, onRemoveTag, onAddPeer, onRemovePeer, onClose,
}: ContentDialogProps) {
  const [newTag, setNewTag] = useState('');
  const [newPeer, setNewPeer] = useState<AbPeer>(EMPTY_PEER);

  async function submitTag(e: React.FormEvent) {
    e.preventDefault();
    if (!newTag.trim()) return;
    await onAddTag(newTag.trim());
    setNewTag('');
  }

  async function submitPeer(e: React.FormEvent) {
    e.preventDefault();
    if (!newPeer.peer_id.trim()) return;
    await onAddPeer(newPeer);
    setNewPeer(EMPTY_PEER);
  }

  return (
    <Modal
      title={`通訊錄內容 — ${profile.name}`}
      size="lg"
      onClose={onClose}
      footer={<button type="button" className="btn" onClick={onClose}>關閉</button>}
    >
      <section className="section">
        <div className="section__header"><h3 className="section__title">標籤</h3></div>
        <form className="row" onSubmit={submitTag} style={{ marginBottom: 'var(--space-3)' }}>
          <label className="sr-only" htmlFor="ab-new-tag">新標籤名稱</label>
          <input
            id="ab-new-tag"
            className="input"
            style={{ maxWidth: 240 }}
            value={newTag}
            onChange={(e) => setNewTag(e.target.value)}
            placeholder="新標籤名稱"
          />
          <button type="submit" className="btn btn--sm" disabled={!newTag.trim()}>
            <Icon name="plus" size={14} />新增
          </button>
        </form>
        {tags.length === 0 ? (
          <p className="text-muted text-sm">尚未建立標籤。標籤可用來在用戶端分類聯絡人。</p>
        ) : (
          <div className="tag-list">
            {tags.map((t) => (
              <span className="tag" key={t.name}>
                {t.name}
                <button type="button" className="tag__remove" aria-label={`刪除標籤 ${t.name}`} onClick={() => onRemoveTag(t)}>
                  <Icon name="close" size={13} />
                </button>
              </span>
            ))}
          </div>
        )}
      </section>

      <section className="section">
        <div className="section__header"><h3 className="section__title">聯絡人</h3></div>
        <form className="stack" onSubmit={submitPeer} style={{ marginBottom: 'var(--space-4)' }}>
          <div className="form-grid">
            <Field label="設備 ID" value={newPeer.peer_id} onChange={(e) => setNewPeer({ ...newPeer, peer_id: e.target.value })} mono required />
            <Field label="別名" value={newPeer.alias} onChange={(e) => setNewPeer({ ...newPeer, alias: e.target.value })} />
            <Field label="帳號" value={newPeer.username} onChange={(e) => setNewPeer({ ...newPeer, username: e.target.value })} />
            <Field label="主機名稱" value={newPeer.hostname} onChange={(e) => setNewPeer({ ...newPeer, hostname: e.target.value })} />
            <Field label="設備級密碼" type="password" value={newPeer.password || ''} onChange={(e) => setNewPeer({ ...newPeer, password: e.target.value })} autoComplete="new-password" hint="選填。優先於通訊錄級密碼。" />
            <Field label="備註" value={newPeer.note || ''} onChange={(e) => setNewPeer({ ...newPeer, note: e.target.value })} />
          </div>
          <div className="form-actions">
            <button type="submit" className="btn btn--primary btn--sm" disabled={!newPeer.peer_id.trim()}>
              <Icon name="plus" size={14} />新增聯絡人
            </button>
          </div>
        </form>

        {peers.length === 0 ? (
          <EmptyState icon="book" title="這份通訊錄還沒有聯絡人" description="新增聯絡人後，擁有存取權限的使用者可在 RustDesk 用戶端看到它們。" />
        ) : (
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">通訊錄聯絡人列表</caption>
              <thead>
                <tr>
                  <th scope="col">設備 ID</th><th scope="col">別名</th><th scope="col">帳號</th><th scope="col">主機名稱</th>
                  <th scope="col" className="table__actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {peers.map((p) => (
                  <tr key={p.peer_id}>
                    <td className="table__id">{p.peer_id}</td><td>{p.alias || '—'}</td><td>{p.username || '—'}</td><td>{p.hostname || '—'}</td>
                    <td className="table__actions">
                      <button type="button" className="btn btn--sm btn--danger" onClick={() => onRemovePeer(p)}>
                        <Icon name="trash" size={14} />移到回收站
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </Modal>
  );
}

interface TrashDialogProps {
  profile: AbProfile;
  peers: AbPeer[];
  onRestore: (p: AbPeer) => void;
  onPurge: (p: AbPeer) => void;
  onClose: () => void;
}

export function TrashDialog({ profile, peers, onRestore, onPurge, onClose }: TrashDialogProps) {
  return (
    <Modal
      title={`回收站 — ${profile.name}`}
      description="刪除的聯絡人會保留在這裡，直到還原或永久刪除。"
      size="lg"
      onClose={onClose}
      footer={<button type="button" className="btn" onClick={onClose}>關閉</button>}
    >
      {peers.length === 0 ? (
        <EmptyState icon="trash" title="回收站是空的" description="從通訊錄刪除的聯絡人會顯示在這裡。" />
      ) : (
        <div className="table-wrap">
          <table className="table">
            <caption className="sr-only">通訊錄回收站</caption>
            <thead>
              <tr><th scope="col">設備 ID</th><th scope="col">別名</th><th scope="col" className="table__actions">操作</th></tr>
            </thead>
            <tbody>
              {peers.map((p) => (
                <tr key={p.peer_id}>
                  <td className="table__id">{p.peer_id}</td><td>{p.alias || '—'}</td>
                  <td className="table__actions">
                    <span className="btn-group">
                      <button type="button" className="btn btn--sm" onClick={() => onRestore(p)}>
                        <Icon name="refresh" size={14} />還原
                      </button>
                      <button type="button" className="btn btn--sm btn--danger" onClick={() => onPurge(p)}>
                        <Icon name="trash" size={14} />永久刪除
                      </button>
                    </span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Modal>
  );
}
