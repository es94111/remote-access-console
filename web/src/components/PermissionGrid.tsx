import { useMemo } from 'react';
import type { PermCatalog } from '../api';

interface PermissionGridProps {
  catalog: PermCatalog;
  /** 目前勾選的權限鍵集合 */
  selected: Set<string>;
  /** 切換某權限鍵的勾選狀態 */
  onToggle: (key: string) => void;
}

/**
 * 權限勾選網格。按群組分區，每群組內多欄 checkbox。
 * 供「管理角色」編輯對話框使用；後端以逗號字串存，前端在此轉成集合操作。
 */
export default function PermissionGrid({ catalog, selected, onToggle }: PermissionGridProps) {
  const groups = useMemo(() => catalog.groups ?? [], [catalog]);
  return (
    <div className="perm-grid">
      {groups.map((g) => (
        <fieldset key={g.key} className="perm-grid__group">
          <legend className="perm-grid__title">{g.label}</legend>
          <div className="perm-grid__items">
            {g.perms.map((p) => {
              const checked = selected.has(p.key);
              return (
                <label key={p.key} className="checkbox perm-grid__item">
                  <input
                    type="checkbox"
                    checked={checked}
                    onChange={() => onToggle(p.key)}
                  />
                  <span className="checkbox__text">{p.label}</span>
                </label>
              );
            })}
          </div>
        </fieldset>
      ))}
    </div>
  );
}