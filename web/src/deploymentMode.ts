export type DeploymentMode = 'lite' | 'managed' | 'unknown' | 'loading';

export function readDeploymentMode(mode: unknown): DeploymentMode {
  // Compat is not implemented. Do not assume an unknown value means Lite.
  return mode === 'lite' || mode === 'managed' ? mode : 'unknown';
}

const unconfirmed = '尚未確認部署模式，無法判定此功能是否生效。';
const unconfirmedCopy = {
  acl: unconfirmed, strategies: unconfirmed, controlRoles: unconfirmed,
  sessions: unconfirmed, relay: unconfirmed,
};

export const modeCopy = {
  lite: {
    badge: 'Lite（一般）',
    acl: '存取規則只影響用戶端可見的設備清單，不具連線層強制力，無法阻擋實際連線。',
    strategies: '可儲存和指派策略，但不會將策略同步到用戶端，也不會在連線層強制套用。',
    controlRoles: '可儲存和指派控制角色，但不會限制實際連線可使用的鍵盤、剪貼簿或檔案傳輸等功能。',
    sessions: '此頁用於受管部署。一般模式不提供工作階段回報或從後台中斷連線。',
    relay: '此處可管理中繼清單及產生用戶端設定，不會在建立連線時動態挑選中繼。',
  },
  managed: {
    badge: 'Managed（受管）',
    acl: '受管核心會在連線至已部署的受控端時檢查存取規則；仍需通過受控端的連線核准或密碼驗證。',
    strategies: '啟用的策略會同步至已部署的受控端。套用優先順序：設備 > 使用者 > 設備群組。',
    controlRoles: '連線至已部署的受控端時，會套用控制角色來限制鍵盤、剪貼簿、檔案傳輸等操作。變更角色後請重新連線。',
    sessions: '顯示已部署受控端回報的工作階段。中斷連線僅適用於受管工作階段。',
    relay: '受管連線在建立工作階段時，會依區域與健康檢查挑選可用的中繼。',
  },
  unknown: { badge: '模式未確認', ...unconfirmedCopy },
  loading: { badge: '模式確認中…', ...unconfirmedCopy },
};
