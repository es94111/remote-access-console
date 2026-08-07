import { useCallback, useEffect, useState } from 'react';
import { api, Device, DeviceGroup } from '../api';

export default function Devices() {
  const [devices, setDevices] = useState<Device[]>([]);
  const [deviceGroups, setDeviceGroups] = useState<DeviceGroup[]>([]);
  const [error, setError] = useState('');

  const load = useCallback(async () => {
    try {
      const [resp, groups] = await Promise.all([api.listDevices(), api.listDeviceGroups()]);
      setDevices(resp.devices);
      setDeviceGroups(groups);
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function toggleStatus(d: Device) {
    try {
      await api.setDeviceStatus(d.guid, d.status === 0 ? 'enable' : 'disable');
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '操作失敗');
    }
  }

  async function remove(d: Device) {
    if (!confirm(`確定刪除設備 ${d.name || d.guid}？`)) return;
    try {
      await api.deleteDevice(d.guid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '刪除失敗');
    }
  }

  async function assignGroup(d: Device, groupGuid: string) {
    try {
      await api.assignDeviceGroup(d.guid, groupGuid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '指派群組失敗');
    }
  }

  return (
    <div>
      <h2>設備管理</h2>
      {error && <div className="status error">{error}</div>}
      <div className="card">
        <table>
          <thead>
            <tr><th>設備 ID</th><th>名稱</th><th>OS</th><th>平台</th><th>群組</th><th>最後上線</th><th>狀態</th><th>操作</th></tr>
          </thead>
          <tbody>
            {devices.map((d) => (
              <tr key={d.guid}>
                <td>{d.guid}</td>
                <td>{d.name || '-'}</td>
                <td>{d.os || '-'}</td>
                <td>{d.platform || '-'}</td>
                <td>
                  <select
                    value={d.device_group_name ?? ''}
                    onChange={(e) => {
                      const g = deviceGroups.find((x) => x.name === e.target.value);
                      assignGroup(d, g ? g.guid : '');
                    }}
                    style={{ padding: '4px 6px', border: '1px solid var(--border)', borderRadius: 4, fontSize: 12 }}
                  >
                    <option value="">未分組</option>
                    {deviceGroups.map((g) => (
                      <option key={g.guid} value={g.name}>{g.name}</option>
                    ))}
                  </select>
                </td>
                <td>{d.last_online ? new Date(d.last_online).toLocaleString() : '-'}</td>
                <td>
                  <span className={`badge ${d.status === 0 ? 'off' : 'ok'}`}>
                    {d.status === 0 ? '停用' : '啟用'}
                  </span>
                </td>
                <td>
                  <button className="btn sm" onClick={() => toggleStatus(d)}>
                    {d.status === 0 ? '啟用' : '停用'}
                  </button>
                  <button className="btn sm danger" onClick={() => remove(d)}>刪除</button>
                </td>
              </tr>
            ))}
            {devices.length === 0 && (
              <tr><td colSpan={8} style={{ textAlign: 'center', color: '#9ca3af' }}>暫無設備</td></tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}
