export type DeploymentMode = 'lite' | 'managed' | 'unknown' | 'loading';

export function readDeploymentMode(mode: unknown): DeploymentMode {
  // Compat is not implemented. Do not assume an unknown value means Lite.
  return mode === 'lite' || mode === 'managed' ? mode : 'unknown';
}

const unconfirmed = '尚未確認部署模式，無法判定此功能是否生效。';
const unconfirmedCopy = {
  acl: unconfirmed, strategies: unconfirmed, controlRoles: unconfirmed,
  sessions: unconfirmed, relay: unconfirmed, groupRelay: unconfirmed,
};

export const modeCopy = {
  lite: {
    badge: 'Lite（一般）',
    acl: '存取規則只影響用戶端可見的設備清單，不具連線層強制力，無法阻擋實際連線。',
    strategies: '可儲存和指派策略，但不會將策略同步到用戶端，也不會在連線層強制套用。',
    controlRoles: '可儲存和指派控制角色，但不會限制實際連線可使用的鍵盤、剪貼簿或檔案傳輸等功能。',
    sessions: '此頁用於受管部署。一般模式不提供受控設備部署票證、工作階段回報或從後台中斷連線。',
    relay: '此處可管理中繼清單及產生用戶端設定；建立連線時由開源核心處理中繼選擇。',
    groupRelay: '一般模式下，管理台的區域規則只在產生用戶端設定時生效，不會介入開源核心在建立連線時的中繼選擇。',
  },
  managed: {
    badge: 'Managed（API 已設定）',
    acl: '僅在受管核心已正確接通時，連線至已部署的受控端才會檢查存取規則；仍需通過受控端的連線核准或密碼驗證。',
    strategies: '受管核心已正確接通時，啟用的策略會同步至已部署的受控端。套用優先順序：設備 > 使用者 > 設備群組。',
    controlRoles: '受管核心已正確接通時，連線至已部署的受控端會套用控制角色來限制鍵盤、剪貼簿、檔案傳輸等操作。變更角色後請重新連線。',
    sessions: '受管核心接通後，此頁顯示已部署受控端回報的工作階段。中斷連線僅適用於受管工作階段。',
    relay: '受管核心接通後，若建立工作階段時未指定中繼，系統會依區域與健康檢查選擇可用的中繼。',
    groupRelay: '受管核心接通後，若建立受管工作階段時未指定中繼，系統會優先使用此區域的可用中繼；該區無可用中繼時，可改用其他區域。',
  },
  unknown: { badge: '模式未確認', ...unconfirmedCopy },
  loading: { badge: '模式確認中…', ...unconfirmedCopy },
};
