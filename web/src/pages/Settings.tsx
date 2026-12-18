import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { Link, useSearchParams } from 'react-router-dom';
import {
  api, ApiToken, ClientBundleRequest, ClientConfigPayload, DeploymentPreset, EmailLog, LdapConfig, LoginPolicy, OidcConfig, OtherSwitches, PermCatalog, RelayGeoipStatus, RelayHealth, RelayServer, SamlBinding, SamlConfig, SmtpConfig,
} from '../api';
import Icon, { type IconName } from '../components/Icon';
import { Alert, ErrorState } from '../components/Feedback';
import { CheckField, Field, SelectField, SubmitButton } from '../components/Form';
import PermissionGrid from '../components/PermissionGrid';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { formatDateTime, TIMEZONE_OPTIONS, useTimezone } from '../timezone';
import { setTimezoneLocal } from '../api';
import { DeploymentModeBadge, DeploymentModeSection, useDeploymentMode } from '../context/DeploymentModeContext';
import { modeCopy } from '../deploymentMode';

type SectionKey =
  | 'audit' | 'tfa' | 'policy' | 'smtp' | 'smtpTest' | 'emails' | 'relay' | 'relayGeoip' | 'oidc' | 'oidcTest'
  | 'saml' | 'samlTest' | 'branding' | 'backup' | 'ldap' | 'ldapTest' | 'other' | 'preset' | 'apiToken'
  | 'hbbsKey' | 'clientConfig' | 'clientBundle' | 'clientWindowsInstaller' | 'timezone';

type SettingsCategory = 'general' | 'security' | 'identity' | 'notifications' | 'deployment' | 'maintenance';

interface SettingsCategoryInfo {
  id: SettingsCategory;
  label: string;
  description: string;
  icon: IconName;
}

const SETTINGS_CATEGORIES: SettingsCategoryInfo[] = [
  { id: 'general', label: '外觀與系統', description: '品牌與全域使用規則。', icon: 'settings' },
  { id: 'security', label: '安全與存取', description: '帳戶防護、登入規則與 API 存取。', icon: 'shield' },
  { id: 'identity', label: '登入整合', description: 'OIDC、SAML 與 LDAP / AD。', icon: 'key' },
  { id: 'notifications', label: '通知', description: '寄信設定、測試與紀錄。', icon: 'mail' },
  { id: 'deployment', label: '伺服器與部署', description: '中繼、用戶端設定與部署封裝。', icon: 'system' },
  { id: 'maintenance', label: '資料與維護', description: '日誌保存與設定備份。', icon: 'logs' },
];

function isSettingsCategory(value: string | null): value is SettingsCategory {
  return SETTINGS_CATEGORIES.some((category) => category.id === value);
}

interface SettingsCategoryGroupProps {
  active: boolean;
  children: ReactNode;
}

/** 保留各表單的 DOM 與未儲存輸入值，只隱藏非目前分類。 */
function SettingsCategoryGroup({ active, children }: SettingsCategoryGroupProps) {
  return <div className="stack settings-category-group" hidden={!active}>{children}</div>;
}

const EMPTY_OTHER: OtherSwitches = {
  only_admin_can_view_logs: false,
  disable_accessible_devices: false,
  allow_share_ab_cross_group: true,
  require_deploy: false,
  sso_jit_enabled: false,
};
const EMPTY_PRESET: DeploymentPreset = {
  address_book_name: '', tag: '', alias: '', password: null, has_password: false, note: '',
};

function emailStatusTone(status: string): 'success' | 'danger' | 'warning' | 'info' | 'neutral' {
  switch (status.toLowerCase()) {
    case 'delivered':
    case 'sent':
      return 'success';
    case 'bounced':
    case 'failed':
    case 'rejected':
      return 'danger';
    case 'queued':
    case 'pending':
      return 'warning';
    default:
      return 'neutral';
  }
}

export default function Settings() {
  const mode = useDeploymentMode();
  const [searchParams, setSearchParams] = useSearchParams();
  const requestedCategory = searchParams.get('section');
  const activeCategory = isSettingsCategory(requestedCategory) ? requestedCategory : 'general';
  const activeCategoryInfo = SETTINGS_CATEGORIES.find((category) => category.id === activeCategory) ?? SETTINGS_CATEGORIES[0];
  const categoryHeadingRef = useRef<HTMLHeadingElement>(null);
  const previousCategoryRef = useRef<SettingsCategory | null>(null);
  const [days, setDays] = useState(90);
  const [tfaEnforced, setTfaEnforced] = useState(false);
  const [policy, setPolicy] = useState<LoginPolicy>({
    password_min_length: 8, password_require_special: false, login_max_attempts: 10,
  });
  const [smtp, setSmtp] = useState<SmtpConfig>({
    provider: 'smtp', smtp_host: '', smtp_port: 587, smtp_user: '', smtp_from: '', zeabur_from: '', has_zeabur_key: false, smtp_oauth_tenant: '', smtp_oauth_client: '', has_smtp_oauth_secret: false, configured: false,
  });
  const [smtpPass, setSmtpPass] = useState('');
  const [smtpOAuthSecret, setSmtpOAuthSecret] = useState('');
  const [zeaburKey, setZeaburKey] = useState('');
  const [smtpTestTo, setSmtpTestTo] = useState('');
  const [emailLogs, setEmailLogs] = useState<EmailLog[]>([]);
  const [relayServers, setRelayServers] = useState<RelayServer[]>([]);
  const [relayHealth, setRelayHealth] = useState<RelayHealth[]>([]);
  const [relayHbbsCommand, setRelayHbbsCommand] = useState('');
  const [relayGeoip, setRelayGeoip] = useState<RelayGeoipStatus | null>(null);
  const [oidc, setOidc] = useState<OidcConfig>({
    oidc_enabled: false, oidc_issuer: '', oidc_client_id: '', oidc_scopes: 'openid profile email', oidc_display_name: 'SSO', has_secret: false,
  });
  const [oidcSecret, setOidcSecret] = useState('');
  const [saml, setSaml] = useState<SamlConfig>({
    saml_enabled: false, saml_entity_id: '', saml_idp_metadata_url: '', saml_idp_sso_url: '', saml_acs_url: '', saml_display_name: 'SAML SSO', has_cert: false, saml_idp_entity_id: '',
  });
  const [samlCert, setSamlCert] = useState('');
  // SAML 預綁定（review2-A N2）：管理員事先把 IdP NameID 綁到本地使用者，
  // 未綁定的管理員無法經 SAML 登入；email 為空的斷言亦須預綁定（N9）。
  const [samlBindings, setSamlBindings] = useState<SamlBinding[]>([]);
  const [bindUserGuid, setBindUserGuid] = useState('');
  const [bindNameId, setBindNameId] = useState('');
  // 自訂品牌
  const [branding, setBranding] = useState<{ app_name: string; logo_data: string; primary_color: string; login_subtitle: string }>({
    app_name: '', logo_data: '', primary_color: '', login_subtitle: '',
  });
  const [brandingKeepLogo, setBrandingKeepLogo] = useState(true);
  const [ldap, setLdap] = useState<LdapConfig>({
    ldap_enabled: false, ldap_url: '', ldap_bind_dn: '', ldap_user_base: '', ldap_user_filter: '(uid={})', ldap_display_name_attr: 'cn', ldap_starttls: false, ldap_search_scope: 'sub', has_password: false,
  });
  const [ldapPass, setLdapPass] = useState('');
  const [other, setOther] = useState<OtherSwitches>(EMPTY_OTHER);
  const [preset, setPreset] = useState<DeploymentPreset>(EMPTY_PRESET);
  // R2-N8：預設密碼用獨立輸入框（不把後端回傳值放進輸入框）；清除用勾選框。
  const [presetPass, setPresetPass] = useState('');
  const [presetClear, setPresetClear] = useState(false);
  const [tokens, setTokens] = useState<ApiToken[]>([]);
  const [tokenName, setTokenName] = useState('');
  const [newToken, setNewToken] = useState('');
  const [copied, setCopied] = useState(false);
  const [permCatalog, setPermCatalog] = useState<PermCatalog>({ groups: [] });
  const [tokenPerms, setTokenPerms] = useState<Set<string>>(new Set());
  const [tokenExpiry, setTokenExpiry] = useState('');
  // 用戶端配置字串與 hbbs 公鑰
  const [hbbsKey, setHbbsKey] = useState('');
  const [clientConfig, setClientConfig] = useState<ClientConfigPayload | null>(null);
  const [configCopied, setConfigCopied] = useState(false);
  const [clientBundle, setClientBundle] = useState<ClientBundleRequest>({
    app_name: '', id_server: '', relay_server: '', api_server: '', hbbs_key: '',
  });
  const [clientBundleManualOverride, setClientBundleManualOverride] = useState(false);
  const [loadError, setLoadError] = useState('');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState<SectionKey | null>(null);
  const [saved, setSaved] = useState<SectionKey | null>(null);
  const [savedText, setSavedText] = useState('');
  const timezone = useTimezone();
  const [timezoneBusy, setTimezoneBusy] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError('');
    try {
      const [ret, tf, pol, sm, oi, sa, br, ld, ot, pr, tk, el, rl, rg, cc, cat, sb] = await Promise.all([
        api.getAuditRetention(), api.getTfaEnforced(), api.getLoginPolicy(), api.getSmtpConfig(),
        api.getOidcConfig(), api.getSamlConfig().catch(() => ({
          saml_enabled: false, saml_entity_id: '', saml_idp_metadata_url: '', saml_idp_sso_url: '', saml_acs_url: '', saml_display_name: 'SAML SSO', has_cert: false, saml_idp_entity_id: '',
        })), api.getBrandingAdmin().catch(() => ({ app_name: '', logo_data: '', primary_color: '', login_subtitle: '' })),
        api.getLdapConfig(), api.getOtherSwitches(),
        api.getDeploymentPreset(), api.listApiTokens(), api.listEmailLogs().catch(() => ({ logs: [] })),
        api.getRelayConfig().catch(() => ({ servers: [], hbbs_command: '', health: [] })),
        api.getRelayGeoipStatus().catch(() => null),
        api.getClientConfig().catch(() => null),
        api.listPermCatalog().catch(() => ({ groups: [] })),
        api.listSamlBindings().catch(() => []),
      ]);
      setDays(ret.audit_retention_days);
      setTfaEnforced(tf.tfa_enforced);
      setPolicy(pol);
      setSmtp(sm);
      setOidc(oi);
      setSaml(sa);
      setBranding(br);
      setLdap(ld);
      setOther(ot);
      setPreset(pr);
      setTokens(tk);
      setEmailLogs(el.logs);
      setPermCatalog(cat);
      setSamlBindings(sb);
      setRelayServers(rl.servers);
      setRelayHealth(rl.health ?? []);
      setRelayHbbsCommand(rl.hbbs_command);
      setRelayGeoip(rg);
      if (cc) {
        setClientConfig(cc);
        setHbbsKey(cc.hbbs_key || '');
        setClientBundle({
          app_name: br.app_name || '',
          id_server: cc.id_server || cc.relay_host,
          relay_server: cc.relay_host,
          api_server: cc.api_server,
          hbbs_key: cc.hbbs_key || '',
        });
      } else {
        // 無法自動偵測時直接開啟手動覆寫，讓管理員能補齊連線參數。
        setClientBundleManualOverride(true);
      }
    } catch (err) {
      setLoadError(err instanceof Error ? err.message : '無法讀取伺服器設定');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  useEffect(() => {
    if (loading) return;
    if (previousCategoryRef.current === null) {
      previousCategoryRef.current = activeCategory;
      return;
    }
    if (previousCategoryRef.current === activeCategory) return;
    previousCategoryRef.current = activeCategory;

    const heading = categoryHeadingRef.current;
    if (!heading) return;
    heading.focus({ preventScroll: true });
    heading.scrollIntoView({ block: 'start' });
  }, [activeCategory, loading]);

  function selectCategory(category: SettingsCategory) {
    const next = new URLSearchParams(searchParams.toString());
    if (category === 'general') next.delete('section');
    else next.set('section', category);
    setSearchParams(next);
  }

  async function runSectionAction(key: SectionKey, fn: () => Promise<string>) {
    setError('');
    setSaved(null);
    setBusy(key);
    try {
      const message = await fn();
      setSavedText(message);
      setSaved(key);
      setTimeout(() => setSaved((cur) => (cur === key ? null : cur)), 4000);
    } catch (err) {
      setError(err instanceof Error ? err.message : '儲存失敗，請稍後再試');
    } finally {
      setBusy(null);
    }
  }

  function submitter(key: SectionKey, fn: () => Promise<string>) {
    return async (e: React.FormEvent) => {
      e.preventDefault();
      await runSectionAction(key, fn);
    };
  }

  const saveAudit = submitter('audit', async () => {
    const resp = await api.setAuditRetention(days);
    setDays(resp.audit_retention_days);
    return '審計日誌保留天數已更新';
  });
  const saveTfa = submitter('tfa', async () => {
    await api.setTfaEnforced(tfaEnforced);
    return '2FA 強制設定已更新';
  });
  const savePolicy = submitter('policy', async () => {
    await api.setLoginPolicy(policy);
    return '登入策略已更新';
  });
  const saveSmtp = submitter('smtp', async () => {
    await api.setSmtpConfig({ ...smtp, smtp_pass: smtpPass, zeabur_api_key: zeaburKey, smtp_oauth_secret: smtpOAuthSecret });
    setSmtpPass('');
    setSmtpOAuthSecret('');
    setZeaburKey('');
    setSmtp(await api.getSmtpConfig());
    return '寄信設定已更新';
  });
  const testSmtp = submitter('smtpTest', async () => {
    const resp = await api.testSmtp(smtpTestTo);
    setEmailLogs((await api.listEmailLogs()).logs);
    return `測試信已寄出至 ${resp.to}`;
  });
  const refreshEmails = submitter('emails', async () => {
    setEmailLogs((await api.listEmailLogs()).logs);
    return '寄信紀錄已更新';
  });
  const checkEmailLogStatus = async (log: EmailLog) => {
    setError('');
    setBusy('emails');
    try {
      const response = await api.emailLogStatus(log.id);
      const status = response.detail?.status ?? response.status;
      if (!status) throw new Error('Zeabur 未回傳寄送狀態');
      setEmailLogs((logs) => logs.map((entry) => (
        entry.id === log.id ? { ...entry, status } : entry
      )));
    } catch (err) {
      setError(err instanceof Error ? err.message : '查詢狀態失敗');
    } finally {
      setBusy(null);
    }
  };
  const saveRelay = submitter('relay', async () => {
    const resp = await api.setRelayConfig(relayServers);
    setRelayServers(resp.servers);
    setRelayHealth(resp.health ?? []);
    setRelayHbbsCommand(resp.hbbs_command);
    return '中繼伺服器設定已更新';
  });
  const refreshGeoip = submitter('relayGeoip', async () => {
    const resp = await api.refreshRelayGeoip();
    setRelayGeoip(await api.getRelayGeoipStatus());
    return `GeoIP 庫已更新（來源：${resp.source}）`;
  });
  const saveOidc = submitter('oidc', async () => {
    await api.setOidcConfig({ ...oidc, oidc_client_secret: oidcSecret });
    setOidcSecret('');
    setOidc(await api.getOidcConfig());
    return 'OIDC 設定已更新';
  });
  const testOidc = submitter('oidcTest', async () => {
    const resp = await api.testOidc();
    return `連線成功：${resp.issuer || oidc.oidc_issuer}`;
  });
  const saveSaml = submitter('saml', async () => {
    await api.setSamlConfig({ ...saml, saml_cert: samlCert });
    setSamlCert('');
    setSaml(await api.getSamlConfig());
    return 'SAML 設定已更新';
  });
  const testSaml = submitter('samlTest', async () => {
    const resp = await api.testSaml();
    return `取得 metadata：entityID=${resp.entity_id || '（無）'}，SSO URL=${resp.sso_url || '（無）'}，憑證=${resp.has_cert ? '已含' : '未含'}`;
  });
  const createSamlBinding = submitter('saml', async () => {
    if (!bindUserGuid.trim() || !bindNameId.trim()) throw new Error('請填寫使用者 guid 與 IdP NameID');
    await api.createSamlBinding({ user_guid: bindUserGuid.trim(), name_id: bindNameId.trim() });
    setBindUserGuid('');
    setBindNameId('');
    setSamlBindings(await api.listSamlBindings());
    return 'SAML 綁定已建立';
  });
  const deleteSamlBinding = async (identityHash: string) => {
    await api.deleteSamlBinding(identityHash);
    setSamlBindings(await api.listSamlBindings());
    setSavedText('SAML 綁定已解除');
    setSaved('saml');
  };
  const saveBranding = submitter('branding', async () => {
    const resp = await api.setBranding({
      app_name: branding.app_name,
      logo_data: branding.logo_data,
      keep_logo: brandingKeepLogo,
      primary_color: branding.primary_color,
      login_subtitle: branding.login_subtitle,
    });
    setBranding(resp);
    setBrandingKeepLogo(true);
    // 觸發前端品牌 context 重載
    window.dispatchEvent(new Event('rustdesk-session-change'));
    return '品牌設定已更新';
  });
  const saveLdap = submitter('ldap', async () => {
    await api.setLdapConfig({ ...ldap, ldap_bind_password: ldapPass });
    setLdapPass('');
    setLdap(await api.getLdapConfig());
    return 'LDAP 設定已更新';
  });
  const testLdap = submitter('ldapTest', async () => {
    await api.testLdap();
    return 'LDAP 連線/綁定成功';
  });
  const saveOther = submitter('other', async () => {
    setOther(await api.setOtherSwitches(other));
    return '其他設定已更新';
  });
  const changeTimezone = async (tz: string) => {
    setError('');
    setSaved(null);
    setTimezoneBusy(true);
    try {
      const resp = await api.setMyTimezone(tz);
      setTimezoneLocal(resp.timezone);
      setSavedText('時區設定已更新');
      setSaved('timezone');
      setTimeout(() => setSaved((cur) => (cur === 'timezone' ? null : cur)), 4000);
    } catch (err) {
      setError(err instanceof Error ? err.message : '更新時區失敗');
    } finally {
      setTimezoneBusy(false);
    }
  };
  const savePreset = submitter('preset', async () => {
    setPreset(await api.setDeploymentPreset({
      ...preset,
      // R4-N4：勾選清除時不送新密碼，避免與 clear_password 並存觸發後端 400。
      password: presetClear ? null : (presetPass || null),
      clear_password: presetClear,
    }));
    setPresetPass('');
    setPresetClear(false);
    return '部署預設已更新';
  });
  const saveHbbsKey = submitter('hbbsKey', async () => {
    const resp = await api.setHbbsKey(hbbsKey);
    setHbbsKey(resp.hbbs_key);
    const cc = await api.getClientConfig();
    setClientConfig(cc);
    return 'hbbs 公開金鑰已更新';
  });
  const refreshClientConfig = submitter('clientConfig', async () => {
    const cc = await api.getClientConfig();
    setClientConfig(cc);
    setHbbsKey(cc.hbbs_key || '');
    if (!clientBundleManualOverride) {
      setClientBundle((current) => ({
        ...current,
        id_server: cc.id_server || cc.relay_host,
        relay_server: cc.relay_host,
        api_server: cc.api_server,
        hbbs_key: cc.hbbs_key || '',
      }));
    }
    return '配置字串已重新產生';
  });
  const downloadClientBundle = submitter('clientBundle', async () => {
    const blob = await api.downloadClientBundle(clientBundleManualOverride ? clientBundle : undefined);
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'rustdesk-deployment.tar.gz';
    a.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    return '自訂用戶端部署封裝已下載';
  });
  const downloadWindowsInstaller = () => runSectionAction('clientWindowsInstaller', async () => {
    const blob = await api.downloadWindowsInstallerBundle(clientBundleManualOverride ? clientBundle : undefined);
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'rustdesk-windows-installer.zip';
    a.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    return 'Windows 一鍵安裝包已下載';
  });
  const createToken = submitter('apiToken', async () => {
    if (!tokenName.trim()) throw new Error('請輸入 Token 名稱');
    const perms = Array.from(tokenPerms);
    const created = await api.createApiToken(tokenName.trim(), perms, tokenExpiry || undefined);
    setTokenName('');
    setTokenPerms(new Set());
    setTokenExpiry('');
    setNewToken(created.token);
    setCopied(false);
    setTokens(await api.listApiTokens());
    return 'API Token 已建立，請立即複製並妥善保管';
  });

  async function deleteToken(token: ApiToken) {
    if (!confirm(`確定刪除 API Token「${token.name}」？使用它的整合將立即失效。`)) return;
    setError('');
    try {
      await api.deleteApiToken(token.guid);
      setTokens(await api.listApiTokens());
    } catch (err) {
      setError(err instanceof Error ? err.message : '刪除 API Token 失敗');
    }
  }

  function actions(key: SectionKey, label = '儲存') {
    return (
      <div className="form-actions">
        <SubmitButton loading={busy === key} loadingText="儲存中…">{label}</SubmitButton>
        {saved === key && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}
      </div>
    );
  }

  if (loading) {
    return (
      <>
        <PageHeader title="設定" description="伺服器層級的安全性與通知設定。" />
        <div className="card" aria-busy="true"><span className="sr-only" role="status">載入設定中…</span><div className="skeleton-table">
          {Array.from({ length: 4 }, (_, i) => <span className="skeleton skeleton--row" key={i} style={{ width: `${70 - i * 10}%` }} />)}
        </div></div>
      </>
    );
  }
  if (loadError) {
    return <><PageHeader title="設定" description="伺服器層級的安全性與通知設定。" /><div className="card"><ErrorState message={loadError} onRetry={load} /></div></>;
  }

  return (
    <>
      <PageHeader title="設定" description="伺服器層級的安全性與通知設定，變更後立即生效。" />
      {error && <Alert tone="error">{error}</Alert>}
      <div className="settings-layout">
        <nav className="settings-nav" aria-label="設定分類">
          <p className="settings-nav__title">設定分類</p>
          <div className="settings-nav__list">
            {SETTINGS_CATEGORIES.map((category) => (
              <Link
                key={category.id}
                to={category.id === 'general' ? '/settings' : `/settings?section=${category.id}`}
                className="settings-nav__item"
                aria-current={activeCategory === category.id ? 'page' : undefined}
              >
                <Icon name={category.icon} size={18} />
                <span className="settings-nav__item-copy">
                  <span className="settings-nav__item-label">{category.label}</span>
                  <span className="settings-nav__item-hint">{category.description}</span>
                </span>
              </Link>
            ))}
          </div>
          <div className="settings-nav__mobile">
            <SelectField label="設定分類" value={activeCategory} onChange={(e) => {
              if (isSettingsCategory(e.target.value)) selectCategory(e.target.value);
            }}>
              {SETTINGS_CATEGORIES.map((category) => <option key={category.id} value={category.id}>{category.label}</option>)}
            </SelectField>
          </div>
        </nav>

        <section className="settings-panel" aria-labelledby="settings-category-title">
          <header className="settings-panel__header">
            <h2 className="settings-panel__title" id="settings-category-title" ref={categoryHeadingRef} tabIndex={-1}>{activeCategoryInfo.label}</h2>
            <p className="settings-panel__desc">{activeCategoryInfo.description}</p>
          </header>

          <SettingsCategoryGroup active={activeCategory === 'general'}>
        <Card title="自訂品牌" description="設定應用名稱、logo、主題色與登入頁副標題，套用到登入頁與管理主控台。">
          <form onSubmit={saveBranding}><div className="stack">
            <Field label="應用名稱" value={branding.app_name} onChange={(e) => setBranding({ ...branding, app_name: e.target.value })} placeholder="RustDesk Server" hint="留空則顯示預設名稱。會套用到登入頁、側邊欄標題、config.json 與通知信件標題。" />
            <div className="field">
              <span className="field__label">Logo</span>
              <div className="row" style={{ alignItems: 'flex-end', gap: 'var(--space-3)' }}>
                <div style={{ flex: '0 0 auto' }}>
                  {branding.logo_data && <img src={branding.logo_data} alt="logo 預覽" style={{ maxHeight: 56, maxWidth: 56, objectFit: 'contain', border: '1px solid var(--color-border)', borderRadius: 6, padding: 4 }} />}
                </div>
                <input
                  type="file"
                  accept="image/png,image/jpeg,image/webp,image/gif"
                  className="input"
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    if (!file) return;
                    if (file.size > 100_000) {
                      setError('Logo 檔案過大，請壓縮至 100KB 以下');
                      return;
                    }
                    const reader = new FileReader();
                    reader.onload = () => {
                      setBranding({ ...branding, logo_data: String(reader.result || '') });
                      setBrandingKeepLogo(false);
                    };
                    reader.readAsDataURL(file);
                  }}
                />
                {branding.logo_data && (
                  <button type="button" className="btn btn--ghost btn--sm" onClick={() => { setBranding({ ...branding, logo_data: '' }); setBrandingKeepLogo(false); }}>
                    <Icon name="trash" size={14} />清除 logo
                  </button>
                )}
              </div>
              <p className="field__hint">建議 ≤ 64×64 PNG，≤ 100KB（不接受 SVG；用戶端建置僅支援 PNG）。會以 data URI 存入設定，不需額外檔案空間。</p>
            </div>
            <Field label="主題色" value={branding.primary_color} onChange={(e) => setBranding({ ...branding, primary_color: e.target.value })} placeholder="#2563eb" hint="套用到按鈕、連結等 accent；留空則使用預設。" mono />
            <div className="row" style={{ alignItems: 'center', gap: 'var(--space-3)' }}>
              <input type="color" value={branding.primary_color || '#2563eb'} onChange={(e) => setBranding({ ...branding, primary_color: e.target.value })} style={{ width: 40, height: 40, padding: 0, border: '1px solid var(--color-border)', background: 'none' }} aria-label="主題色色盤" />
              <span className="text-muted text-sm">色盤預覽</span>
            </div>
            <Field label="登入頁副標題" value={branding.login_subtitle} onChange={(e) => setBranding({ ...branding, login_subtitle: e.target.value })} placeholder="請以管理員帳號登入以管理使用者與設備" />
          </div>{actions('branding')}</form>
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'maintenance'}>
        <Card title="審計日誌輪替" description="超過指定天數的審計日誌會由背景任務自動刪除。">
          <form onSubmit={saveAudit}><Field label="保留天數" type="number" min={1} max={3650} value={days} onChange={(e) => setDays(Number(e.target.value))} hint="範圍 1–3650 天。設得越長，資料庫佔用越大。" required />{actions('audit')}</form>
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'security'}>
        <Card title="兩步驟驗證" description="提高帳號安全性的全域開關。">
          <form onSubmit={saveTfa}><CheckField label="強制所有使用者啟用 2FA" hint="開啟後，尚未設定 2FA 的使用者將無法登入，直到完成綁定。" checked={tfaEnforced} onChange={(e) => setTfaEnforced(e.target.checked)} />{actions('tfa')}</form>
        </Card>

        <Card title="登入策略" description="密碼強度與登入失敗鎖定規則。">
          <form onSubmit={savePolicy}><div className="stack">
            <Field label="密碼最小長度" type="number" min={4} max={64} value={policy.password_min_length} onChange={(e) => setPolicy({ ...policy, password_min_length: Number(e.target.value) })} required />
            <CheckField label="密碼需包含特殊字元" checked={policy.password_require_special} onChange={(e) => setPolicy({ ...policy, password_require_special: e.target.checked })} />
            <Field label="5 分鐘內最大失敗登入次數" type="number" min={1} max={100} value={policy.login_max_attempts} onChange={(e) => setPolicy({ ...policy, login_max_attempts: Number(e.target.value) })} hint="超過此次數後，該來源會被暫時封鎖。" required />
          </div>{actions('policy')}</form>
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'notifications'}>
        <Card title="寄信設定" description="用於寄送 Email 登入驗證碼與系統通知。" actions={<StatusBadge tone={smtp.configured ? 'success' : 'warning'}>{smtp.configured ? '已設定' : '未設定'}</StatusBadge>}>
          {!smtp.configured && <Alert tone="warning">尚未設定寄信，Email 登入驗證碼功能無法使用。</Alert>}
          <form onSubmit={saveSmtp}><div className="stack">
            <SelectField label="寄送方式" value={smtp.provider} onChange={(e) => setSmtp({ ...smtp, provider: e.target.value })}>
              <option value="smtp">SMTP</option>
              <option value="zeabur">Zeabur Email</option>
              <option value="microsoft365">Microsoft 365 OAuth2</option>
            </SelectField>
            {smtp.provider === 'zeabur' ? (
              <>
                <Field label="API Key" type="password" value={zeaburKey} onChange={(e) => setZeaburKey(e.target.value)} placeholder={smtp.has_zeabur_key ? '（已設定，留空不變）' : ''} hint="在 Zeabur Email 管理頁建立 API 金鑰；留空表示不變更現有金鑰。" autoComplete="new-password" mono />
                <Field label="寄件人" type="email" value={smtp.zeabur_from} onChange={(e) => setSmtp({ ...smtp, zeabur_from: e.target.value })} placeholder="hello@yourdomain.com" hint="需為已在 Zeabur 驗證的網域位址。" mono />
              </>
            ) : smtp.provider === 'microsoft365' ? (
              <>
                <Field label="Tenant ID" required value={smtp.smtp_oauth_tenant} onChange={(e) => setSmtp({ ...smtp, smtp_oauth_tenant: e.target.value })} mono />
                <Field label="Client ID" required value={smtp.smtp_oauth_client} onChange={(e) => setSmtp({ ...smtp, smtp_oauth_client: e.target.value })} mono />
                <Field label="Client Secret" type="password" required={!smtp.has_smtp_oauth_secret} value={smtpOAuthSecret} onChange={(e) => setSmtpOAuthSecret(e.target.value)} autoComplete="new-password" />
                <Field label="Exchange Online 帳號" type="email" required value={smtp.smtp_user} onChange={(e) => setSmtp({ ...smtp, smtp_user: e.target.value })} />
                <Field label="寄件人" type="email" required value={smtp.smtp_from} onChange={(e) => setSmtp({ ...smtp, smtp_from: e.target.value })} />
              </>
            ) : (
              <>
                <Field label="主機" value={smtp.smtp_host} onChange={(e) => setSmtp({ ...smtp, smtp_host: e.target.value })} placeholder="smtp.example.com" autoComplete="off" mono />
                <Field label="連接埠" type="number" min={1} max={65535} value={smtp.smtp_port} onChange={(e) => setSmtp({ ...smtp, smtp_port: Number(e.target.value) })} hint="常見為 587（STARTTLS）或 465（SSL）。" />
                <Field label="帳號" value={smtp.smtp_user} onChange={(e) => setSmtp({ ...smtp, smtp_user: e.target.value })} autoComplete="off" />
                <Field label="密碼" type="password" value={smtpPass} onChange={(e) => setSmtpPass(e.target.value)} autoComplete="new-password" hint="留空表示不變更現有密碼。" />
                <Field label="寄件人" type="email" value={smtp.smtp_from} onChange={(e) => setSmtp({ ...smtp, smtp_from: e.target.value })} placeholder="noreply@example.com" mono />
              </>
            )}
          </div>{actions('smtp')}</form>
        </Card>

        <Card title="寄信測試" description="寄一封測試信，確認設定是否正確。">
          <form onSubmit={testSmtp}><Field label="收件人" type="email" inputMode="email" value={smtpTestTo} onChange={(e) => setSmtpTestTo(e.target.value)} placeholder="test@example.com" hint="留空則寄到上方設定的寄件人位址。" />{actions('smtpTest', '寄出測試信')}</form>
        </Card>

        <Card title="寄信紀錄" description="最近寄出的信件與狀態；Zeabur 提供者可查詢即時狀態。" actions={<button type="button" className="btn" onClick={refreshEmails} disabled={busy === 'emails'}><Icon name="refresh" size={16} />重新整理</button>}>
          {emailLogs.length === 0 ? <p className="text-muted text-sm">尚未有寄信紀錄。</p> : <div className="table-wrap"><table className="table"><caption className="sr-only">寄信紀錄</caption><thead><tr><th scope="col">時間</th><th scope="col">收件人</th><th scope="col">主旨</th><th scope="col">提供者</th><th scope="col">狀態</th><th scope="col" className="table__actions">操作</th></tr></thead><tbody>
            {emailLogs.map((log) => <tr key={log.id}><td className="table__time">{formatDateTime(log.created_at, timezone)}</td><td>{log.recipient}</td><td className="table__truncate" style={{ maxWidth: 200 }}>{log.subject}</td><td>{log.provider === 'zeabur' ? 'Zeabur' : log.provider === 'microsoft365' ? 'Microsoft 365' : 'SMTP'}</td><td><StatusBadge tone={emailStatusTone(log.status)}>{log.status}</StatusBadge></td><td className="table__actions">{log.provider === 'zeabur' && log.email_id ? <button type="button" className="btn btn--sm" onClick={() => checkEmailLogStatus(log)} disabled={busy === 'emails'}><Icon name="refresh" size={14} />查詢狀態</button> : <span className="text-muted text-sm">—</span>}</td></tr>)}
          </tbody></table></div>}
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'deployment'}>
        <Card title="部署模式" description="徽章顯示後端設定，不代表連線核心已上線或個別設備已受管。" actions={<DeploymentModeBadge />}>
          <DeploymentModeSection>
            <StatusBadge tone="neutral" dot={false}>Compat（未提供）</StatusBadge>
          </DeploymentModeSection>
        </Card>
        <Card title="中繼伺服器" description={modeCopy[mode].relay}>
          <form onSubmit={saveRelay}><div className="stack">
            {relayServers.length === 0 && <Alert tone="warning">尚未設定中繼伺服器，「自訂用戶端設定」下載將無法使用。</Alert>}
            {relayServers.map((s, i) => (
              <div className="row" key={i} style={{ alignItems: 'flex-end' }}>
                <Field label="主機" value={s.host} onChange={(e) => { const next = [...relayServers]; next[i] = { ...s, host: e.target.value }; setRelayServers(next); }} placeholder="relay.example.com" mono />
                <Field label="連接埠" type="number" min={1} max={65535} value={s.port} onChange={(e) => { const next = [...relayServers]; next[i] = { ...s, port: Number(e.target.value) }; setRelayServers(next); }} hint="預設 21117。" />
                <Field label="區域" value={s.region || ''} onChange={(e) => { const next = [...relayServers]; next[i] = { ...s, region: e.target.value }; setRelayServers(next); }} placeholder="TW / JP / US" hint="ISO 國碼或標籤，供 GeoIP 自動選擇比對。" mono />
                <Field label="備註" value={s.note} onChange={(e) => { const next = [...relayServers]; next[i] = { ...s, note: e.target.value }; setRelayServers(next); }} placeholder="例如：東京機房" />
                <button type="button" className="btn btn--danger" onClick={() => setRelayServers(relayServers.filter((_, j) => j !== i))}><Icon name="trash" size={14} />移除</button>
              </div>
            ))}
            <div className="form-actions">
              <button type="button" className="btn" onClick={() => setRelayServers([...relayServers, { host: '', port: 21117, note: '', region: '' }])}><Icon name="plus" size={16} />新增中繼伺服器</button>
              <SubmitButton loading={busy === 'relay'} loadingText="儲存中…">儲存</SubmitButton>
              {saved === 'relay' && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}
            </div>
            {relayHbbsCommand && (
              <div className="field">
                <span className="field__label">hbbs 啟動參數</span>
                <div className="secret-block">hbbs -r {relayHbbsCommand}</div>
                <p className="field__hint">此啟動參數供 Lite（一般）模式的開源 hbbs 部署使用。</p>
              </div>
            )}
            {relayHealth.length > 0 && <div className="field">
              <span className="field__label">中繼 TCP 檢查</span>
              <ul className="stack">
                {relayHealth.map((relay) => <li key={relay.address} className="row">
                  <code>{relay.address}</code>
                  <StatusBadge tone={relay.online ? 'success' : 'danger'}>{relay.online ? '可用' : '無法連線'}</StatusBadge>
                  {relay.latency_ms !== null && <span className="text-muted">{relay.latency_ms} ms</span>}
                </li>)}
              </ul>
            </div>}
            <div className="field" style={{ borderTop: '1px solid var(--color-border)', paddingTop: 'var(--space-3)' }}>
              <span className="field__label">GeoIP 庫狀態</span>
              {relayGeoip ? (
                <div className="stack">
                  <p className="text-muted text-sm">
                    來源：<strong>{relayGeoip.source === 'maxmind' ? 'MaxMind GeoLite2' : relayGeoip.source === 'dbip' ? 'DB-IP lite' : '未啟用'}</strong>
                    ；{relayGeoip.available
                      ? `已就緒${relayGeoip.db_age_days !== null ? `，資料庫 ${relayGeoip.db_age_days} 天前更新` : ''}`
                      : '尚未就緒（下載中或未設定）'}
                    ；{relayGeoip.has_maxmind_key ? '已設定 MaxMind license key' : '未設定 key（使用 DB-IP 免費庫）'}
                  </p>
                  {relayGeoip.source === 'dbip' && (
                    <p className="field__hint">地理資料由 <a href="https://db-ip.com/" target="_blank" rel="noreferrer">DB-IP</a> 提供。</p>
                  )}
                  <div className="form-actions">
                    <button type="button" className="btn" onClick={refreshGeoip} disabled={busy === 'relayGeoip'}><Icon name="refresh" size={16} />立即更新</button>
                    {saved === 'relayGeoip' && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}
                  </div>
                </div>
              ) : <p className="text-muted text-sm">無法讀取 GeoIP 庫狀態。</p>}
            </div>
          </div></form>
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'identity'}>
        <Card title="OIDC（SSO）" description="連接 OpenID Connect 身分供應商（Azure AD / Google / Keycloak 等）。" actions={<StatusBadge tone={oidc.oidc_enabled ? 'success' : 'warning'}>{oidc.oidc_enabled ? '已啟用' : '未啟用'}</StatusBadge>}>
          <form onSubmit={saveOidc}><div className="stack">
            <CheckField label="啟用 OIDC 登入" checked={oidc.oidc_enabled} onChange={(e) => setOidc({ ...oidc, oidc_enabled: e.target.checked })} />
            <Field label="Issuer（簽發者）" value={oidc.oidc_issuer} onChange={(e) => setOidc({ ...oidc, oidc_issuer: e.target.value })} placeholder="https://login.microsoftonline.com/<tenant>/v2.0" mono />
            <Field label="Client ID" value={oidc.oidc_client_id} onChange={(e) => setOidc({ ...oidc, oidc_client_id: e.target.value })} mono />
            <Field label="Client Secret" type="password" value={oidcSecret} onChange={(e) => setOidcSecret(e.target.value)} placeholder={oidc.has_secret ? '（已設定，留空不變）' : ''} hint="留空表示不變更現有 secret。" autoComplete="new-password" />
            <Field label="Scopes" value={oidc.oidc_scopes} onChange={(e) => setOidc({ ...oidc, oidc_scopes: e.target.value })} hint="通常為 openid profile email，以空白分隔。" mono />
            <Field label="登入鈕顯示名稱" value={oidc.oidc_display_name} onChange={(e) => setOidc({ ...oidc, oidc_display_name: e.target.value })} placeholder="SSO" />
          </div>{actions('oidc')}</form>
          <div className="form-actions"><button type="button" className="btn" onClick={testOidc} disabled={busy === 'oidcTest'}><Icon name="wifi" size={16} />測試 discovery</button>{saved === 'oidcTest' && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}</div>
        </Card>

        <Card title="SAML（SSO）" description="連接 SAML 2.0 身分供應商（Azure AD / Okta / Keycloak 等）。SP-initiated：Redirect 到 IdP → ACS 回呼。" actions={<StatusBadge tone={saml.saml_enabled ? 'success' : 'warning'}>{saml.saml_enabled ? '已啟用' : '未啟用'}</StatusBadge>}>
          <form onSubmit={saveSaml}><div className="stack">
            <CheckField label="啟用 SAML 登入" checked={saml.saml_enabled} onChange={(e) => setSaml({ ...saml, saml_enabled: e.target.checked })} />
            <Field label="SP Entity ID" value={saml.saml_entity_id} onChange={(e) => setSaml({ ...saml, saml_entity_id: e.target.value })} placeholder="https://admin.example.com" hint="本服務的 entityID，需與 IdP 登記值一致。" mono />
            <Field label="IdP Metadata URL" value={saml.saml_idp_metadata_url} onChange={(e) => setSaml({ ...saml, saml_idp_metadata_url: e.target.value })} placeholder="https://idp.example.com/metadata" hint="測試按鈕會抓此 URL 解析 entityID 與 SSO URL。" mono />
            <Field label="IdP Entity ID" value={saml.saml_idp_entity_id || ''} onChange={(e) => setSaml({ ...saml, saml_idp_entity_id: e.target.value })} placeholder="https://idp.example.com" hint="Assertion Issuer 驗證基準；留空時由 Metadata URL 自動填入。未設定時 Issuer 只做非空檢查（降級模式），且綁定會失效，請務必填寫。變更 IdP entityID 會使全部既有綁定失效，須重新綁定。" mono />
            <Field label="IdP SSO URL" value={saml.saml_idp_sso_url} onChange={(e) => setSaml({ ...saml, saml_idp_sso_url: e.target.value })} placeholder="https://idp.example.com/sso" mono />
            <Field label="ACS URL" value={saml.saml_acs_url} onChange={(e) => setSaml({ ...saml, saml_acs_url: e.target.value })} placeholder="https://admin.example.com/api/saml/acs" hint="留空則預設為 /api/saml/acs（相對路徑）。需與 IdP 登記值一致。" mono />
            <div className="field">
              <span className="field__label">IdP 公鑰（PEM）</span>
              <textarea className="input" rows={4} value={samlCert} onChange={(e) => setSamlCert(e.target.value)} placeholder={saml.has_cert ? '（已設定，貼上新值覆寫；留空不變）' : '-----BEGIN CERTIFICATE-----…-----END CERTIFICATE-----'} spellCheck={false} style={{ fontFamily: 'var(--font-mono, monospace)' }} />
              <p className="field__hint">用於驗證 SAML Response 簽章；未驗簽或驗簽失敗一律拒絕登入。留空表示不變更。</p>
            </div>
            <Field label="登入鈕顯示名稱" value={saml.saml_display_name} onChange={(e) => setSaml({ ...saml, saml_display_name: e.target.value })} placeholder="SAML SSO" />
          </div>{actions('saml')}</form>
          <div className="form-actions"><button type="button" className="btn" onClick={testSaml} disabled={busy === 'samlTest'}><Icon name="wifi" size={16} />測試 metadata</button>{saved === 'samlTest' && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}</div>
          <div className="stack" style={{ marginTop: 16 }}>
            <h4>SAML 預綁定（管理員專用）</h4>
            <p className="field__hint">未綁定的管理員無法經 SAML 登入；email 為空的斷言也必須先預綁定。NameID 須與 IdP 斷言完全一致，綁定以雜湊儲存。</p>
            <Field label="使用者 guid" value={bindUserGuid} onChange={(e) => setBindUserGuid(e.target.value)} placeholder="使用者管理頁的 guid" mono />
            <Field label="IdP NameID" value={bindNameId} onChange={(e) => setBindNameId(e.target.value)} placeholder="例如 alice@example.com" mono />
            <div className="form-actions"><button type="button" className="btn btn--primary" onClick={createSamlBinding} disabled={busy === 'saml'}>建立綁定</button></div>
            {samlBindings.length > 0 && <ul className="stack">
              {samlBindings.map((b) => (
                <li key={b.identity_hash} className="field__hint">{b.user_name}（{b.user_guid}）· {b.created_at} <button type="button" className="btn" onClick={() => void deleteSamlBinding(b.identity_hash)}>解除綁定</button></li>
              ))}
            </ul>}
          </div>
        </Card>

        <Card title="LDAP / Active Directory" description="讓使用者以既有的 LDAP/AD 帳號登入；首次成功會自動建立使用者。" actions={<StatusBadge tone={ldap.ldap_enabled ? 'success' : 'warning'}>{ldap.ldap_enabled ? '已啟用' : '未啟用'}</StatusBadge>}>
          <form onSubmit={saveLdap}><div className="stack">
            <CheckField label="啟用 LDAP 登入" checked={ldap.ldap_enabled} onChange={(e) => setLdap({ ...ldap, ldap_enabled: e.target.checked })} />
            <Field label="LDAP URL" value={ldap.ldap_url} onChange={(e) => setLdap({ ...ldap, ldap_url: e.target.value })} placeholder="ldap://dc.example.com:389 或 ldaps://..." mono />
            <CheckField label="使用 StartTLS" checked={ldap.ldap_starttls} onChange={(e) => setLdap({ ...ldap, ldap_starttls: e.target.checked })} />
            <SelectField label="搜尋範圍" value={ldap.ldap_search_scope} onChange={(e) => setLdap({ ...ldap, ldap_search_scope: e.target.value })}>
              <option value="sub">整個子樹</option>
              <option value="one">單層</option>
            </SelectField>
            <Field label="Bind DN（服務帳號）" value={ldap.ldap_bind_dn} onChange={(e) => setLdap({ ...ldap, ldap_bind_dn: e.target.value })} placeholder="cn=admin,dc=example,dc=com" hint="用來搜尋使用者 DN 的服務帳號；留空則匿名 bind。" mono />
            <Field label="Bind 密碼" type="password" value={ldapPass} onChange={(e) => setLdapPass(e.target.value)} placeholder={ldap.has_password ? '（已設定，留空不變）' : ''} hint="留空表示不變更現有密碼。" autoComplete="new-password" />
            <Field label="使用者搜尋基準" value={ldap.ldap_user_base} onChange={(e) => setLdap({ ...ldap, ldap_user_base: e.target.value })} placeholder="ou=users,dc=example,dc=com" mono />
            <Field label="使用者篩選器" value={ldap.ldap_user_filter} onChange={(e) => setLdap({ ...ldap, ldap_user_filter: e.target.value })} hint="{ } 會被替換成使用者名稱。AD 常用 (sAMAccountName={})。" mono />
            <Field label="顯示名稱屬性" value={ldap.ldap_display_name_attr} onChange={(e) => setLdap({ ...ldap, ldap_display_name_attr: e.target.value })} hint="如 cn 或 displayName；email 固定取 mail 屬性。" mono />
          </div>{actions('ldap')}</form>
          <div className="form-actions"><button type="button" className="btn" onClick={testLdap} disabled={busy === 'ldapTest'}><Icon name="wifi" size={16} />測試連線</button>{saved === 'ldapTest' && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}</div>
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'general'}>
        <Card title="時區顯示" description="主控台各頁的日期時間（審計日誌、設備最後上線、寄信紀錄等）依此時區顯示；此偏好跟隨登入帳號。">
          <div className="stack">
            <SelectField
              label="時區"
              value={timezone}
              onChange={(e) => changeTimezone(e.target.value)}
              hint="選擇「使用瀏覽器預設」以外的時區後，所有日期時間都會換算到該時區顯示。"
            >
              <option value="">使用瀏覽器預設</option>
              {TIMEZONE_OPTIONS.map((opt) => <option key={opt.value} value={opt.value}>{opt.label}</option>)}
            </SelectField>
            <div className="form-actions">
              {timezoneBusy && <span className="badge"><span className="btn__spinner" aria-hidden="true" />儲存中…</span>}
              {saved === 'timezone' && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}
            </div>
          </div>
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'general'}>
        <Card title="其他" description="日誌可見性、裝置清單與跨群組通訊錄共享規則。">
          <form onSubmit={saveOther}><div className="stack">
            <CheckField label="只有管理員可檢視日誌" hint="開啟後，具備日誌權限的一般管理角色也無法檢視或匯出日誌。" checked={other.only_admin_can_view_logs} onChange={(e) => setOther({ ...other, only_admin_can_view_logs: e.target.checked })} />
            <CheckField label="停用可存取裝置清單" hint="用戶端將無法取得帳號可存取的裝置與群組清單。" checked={other.disable_accessible_devices} onChange={(e) => setOther({ ...other, disable_accessible_devices: e.target.checked })} />
            <CheckField label="允許跨群組共享通訊錄" hint="關閉後，非管理員不能將通訊錄共享給其他使用者群組。" checked={other.allow_share_ab_cross_group} onChange={(e) => setOther({ ...other, allow_share_ab_cross_group: e.target.checked })} />
            <CheckField label="新設備需部署" hint="開啟後，新設備必須以 --deploy 搭配 API Token 註冊（官方「Require deployment for new devices」）。" checked={other.require_deploy} onChange={(e) => setOther({ ...other, require_deploy: e.target.checked })} />
            <CheckField label="SSO 自動建帳號（JIT）" hint="開啟後，OIDC/SAML/LDAP 登入時帳號不存在會自動建立（email 未驗證）。預設關閉：須管理員先建帳號或預綁定。開啟即代表任何通過 IdP 驗證的人都會自動取得本系統帳號，請審慎開啟。" checked={other.sso_jit_enabled ?? false} onChange={(e) => setOther({ ...other, sso_jit_enabled: e.target.checked })} />
          </div>{actions('other')}</form>
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'deployment'}>
        <Card title="部署預設" description="透過部署 Token 註冊的新裝置會自動套用這些通訊錄資料；通訊錄名稱留空可停用。">
          <form onSubmit={savePreset}><div className="stack">
            <Field label="通訊錄名稱" value={preset.address_book_name} onChange={(e) => setPreset({ ...preset, address_book_name: e.target.value })} placeholder="公司裝置" />
            <Field label="標籤" value={preset.tag} onChange={(e) => setPreset({ ...preset, tag: e.target.value })} placeholder="已部署" />
            <Field label="裝置別名" value={preset.alias} onChange={(e) => setPreset({ ...preset, alias: e.target.value })} hint="所有新部署裝置會使用此別名；留空則使用設備 ID。" />
            <Field label="預設連線密碼" type="password" value={presetPass} onChange={(e) => setPresetPass(e.target.value)} placeholder={preset.has_password ? '（已設定，留空不變）' : ''} hint={presetClear ? '已勾選清除，送出後將清除已設密碼。' : '留空表示不變更現有密碼。'} autoComplete="new-password" disabled={presetClear} />
            {preset.has_password && <label className="checkbox"><input type="checkbox" checked={presetClear} onChange={(e) => { setPresetClear(e.target.checked); if (e.target.checked) setPresetPass(''); }} /> 清除已設定的預設連線密碼</label>}
            <Field label="備註" value={preset.note} onChange={(e) => setPreset({ ...preset, note: e.target.value })} />
          </div>{actions('preset')}</form>
        </Card>

        <Card title="自訂用戶端設定與部署封裝" description="產生 config.json、配置字串或跨平台部署封裝，讓官方 RustDesk 用戶端套用 ID、Relay、API 與公開金鑰。">
          <div className="stack">
            <form onSubmit={saveHbbsKey} className="field">
              <span className="field__label">hbbs 公開金鑰</span>
              <textarea
                className="input"
                rows={2}
                value={hbbsKey}
                onChange={(e) => setHbbsKey(e.target.value)}
                placeholder="貼上 data/hbbs/id_ed25519.pub 的內容（如 hbbs.example.com:1234567890abcdef...）"
                spellCheck={false}
                style={{ fontFamily: 'var(--font-mono, monospace)' }}
              />
              <p className="field__hint">
                填入 hbbs 首次啟動產生的公鑰（<code>data/hbbs/id_ed25519.pub</code> 內容），會寫入 config.json 與配置字串，用戶端套用後即可加密連線。也可用環境變數 <code>HBBS_PUBLIC_KEY</code> 設定（優先）。
              </p>
              <div className="form-actions">
                <SubmitButton loading={busy === 'hbbsKey'} loadingText="儲存中…">儲存金鑰</SubmitButton>
                {saved === 'hbbsKey' && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}
              </div>
            </form>

            {clientConfig ? (
              <>
                <div className="field">
                  <span className="field__label">配置字串（剪貼簿匯入 / --config）</span>
                  <div className="secret-block" style={{ whiteSpace: 'pre-wrap', wordBreak: 'break-all' }}>{clientConfig.config_string}</div>
                  <p className="field__hint">
                    將此字串複製後，在用戶端「設定 → 網路 → 匯入伺服器配置」貼上；或於命令列執行 <code>rustdesk.exe --config &quot;&lt;配置字串&gt;&quot;</code>。
                  </p>
                  <div className="form-actions">
                    <button type="button" className="btn" onClick={async () => { setError(''); try { await navigator.clipboard.writeText(clientConfig.config_string); setConfigCopied(true); setTimeout(() => setConfigCopied(false), 2000); } catch { setError('複製失敗，請手動選取文字複製'); } }}>
                      <Icon name="copy" size={16} />{configCopied ? '已複製' : '複製配置字串'}
                    </button>
                    <button type="button" className="btn" onClick={refreshClientConfig} disabled={busy === 'clientConfig'}><Icon name="refresh" size={16} />重新產生</button>
                    {saved === 'clientConfig' && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}
                  </div>
                </div>

                <div className="field">
                  <span className="field__label">config.json（放置於用戶端設定目錄）</span>
                  <p className="text-muted text-sm">
                    下載後將檔案放到用戶端設定目錄（Windows：<code>%APPDATA%\RustDesk\config</code>；Linux：<code>~/.config/rustdesk/config</code>），或使用「設定 → 網路」手動填入。目前指向 ID <code>{clientConfig.id_server}</code>、Relay <code>{clientConfig.relay_host}</code>、API <code>{clientConfig.api_server}</code>。
                  </p>
                  <div className="form-actions">
                    <button
                      type="button"
                      className="btn"
                      onClick={async () => {
                        setError('');
                        try {
                          const blob = await api.downloadClientConfig();
                          const url = URL.createObjectURL(blob);
                          const a = document.createElement('a');
                          a.href = url;
                          a.download = 'config.json';
                          a.click();
                          window.setTimeout(() => URL.revokeObjectURL(url), 1000);
                        } catch (err) {
                          setError(err instanceof Error ? err.message : '下載用戶端設定失敗');
                        }
                      }}
                    >
                      <Icon name="download" size={16} />下載 config.json
                    </button>
                  </div>
                </div>

                <div className="field" style={{ borderTop: '1px solid var(--color-border)', paddingTop: 'var(--space-3)' }}>
                  <span className="field__label">手動配置</span>
                  <p className="text-muted text-sm">
                    在用戶端主畫面點 ID 旁的 <code>[ ⋮ ]</code> → 網路，解鎖後填入：<strong>ID 伺服器</strong> = <code>{clientConfig.id_server}</code>（hbbs 主機）、<strong>Relay</strong> = <code>{clientConfig.relay_host}</code>（hbbr 主機）、<strong>Key</strong> = hbbs 公鑰（上方）、<strong>API 伺服器</strong> = <code>{clientConfig.api_server}</code>。
                  </p>
                </div>
              </>
            ) : (
              <Alert tone="warning">無法讀取用戶端配置：尚未設定中繼伺服器（「中繼伺服器」卡片），或 API 尚未就緒。設定中繼伺服器後即可產生 config.json 與配置字串。</Alert>
            )}

            <div className="field" style={{ borderTop: '1px solid var(--color-border)', paddingTop: 'var(--space-3)' }}>
              <span className="field__label">自訂用戶端生成器（部署封裝）</span>
              <p className="text-muted text-sm">
                預設會直接讀取目前伺服器的設定，產生可交付給使用者的 Windows 一鍵安裝包或跨平台設定套用封裝。Windows 一鍵安裝包內含未改寫的官方 RustDesk x64 MSI 與自動設定啟動器。
              </p>
              <form onSubmit={downloadClientBundle} className="stack" style={{ marginTop: 'var(--space-3)' }}>
                <div className="field">
                  <span className="field__label">自動偵測的伺服器設定</span>
                  {clientConfig ? (
                    <p className="text-muted text-sm">
                      ID：<code>{clientConfig.id_server}</code>　Relay：<code>{clientConfig.relay_host}</code>　API：<code>{clientConfig.api_server}</code>　公開金鑰：{clientConfig.hbbs_key ? '已設定' : '未設定'}
                    </p>
                  ) : (
                    <Alert tone="warning">目前無法自動偵測伺服器設定。請先檢查中繼伺服器設定，或改用下方手動覆寫。</Alert>
                  )}
                  <div className="form-actions">
                    <button type="button" className="btn btn--sm" onClick={refreshClientConfig} disabled={busy !== null}><Icon name="refresh" size={14} />重新偵測</button>
                  </div>
                  <p className="field__hint">按下下載時，系統會再次從伺服器讀取最新設定，不會依賴此頁面較早的預填資料。</p>
                </div>

                <CheckField
                  label="設定不正確時，手動修改參數"
                  hint="勾選後才會以以下欄位覆寫自動偵測結果；未勾選時不需填寫。"
                  checked={clientBundleManualOverride}
                  onChange={(e) => setClientBundleManualOverride(e.target.checked)}
                />

                {clientBundleManualOverride && <div className="stack" style={{ padding: 'var(--space-3)', border: '1px solid var(--color-border)', borderRadius: 'var(--radius-md)' }}>
                  <Field label="用戶端顯示名稱" value={clientBundle.app_name} onChange={(e) => setClientBundle({ ...clientBundle, app_name: e.target.value })} placeholder="例如：Acme Remote" hint="用於封裝名稱與 config.json；留空時沿用目前品牌名稱。" />
                  <Field label="ID 伺服器（hbbs）" value={clientBundle.id_server} onChange={(e) => setClientBundle({ ...clientBundle, id_server: e.target.value })} placeholder="hbbs.example.com 或 hbbs.example.com:21116" required mono />
                  <Field label="Relay 伺服器（hbbr）" value={clientBundle.relay_server} onChange={(e) => setClientBundle({ ...clientBundle, relay_server: e.target.value })} placeholder="hbbr.example.com:21117" required mono />
                  <Field label="API 伺服器" value={clientBundle.api_server} onChange={(e) => setClientBundle({ ...clientBundle, api_server: e.target.value })} placeholder="https://api.example.com（留空時依 ID 伺服器推導）" mono />
                  <Field label="hbbs 公開金鑰" value={clientBundle.hbbs_key} onChange={(e) => setClientBundle({ ...clientBundle, hbbs_key: e.target.value })} placeholder="留空時沿用上方已儲存的金鑰" mono />
                </div>}
                <div className="form-actions">
                  <button type="button" className="btn btn--primary" onClick={downloadWindowsInstaller} disabled={busy !== null}>
                    {busy === 'clientWindowsInstaller' && <span className="btn__spinner" aria-hidden="true" />}
                    <Icon name="download" size={16} />{busy === 'clientWindowsInstaller' ? '正在取得官方 MSI…' : '下載 Windows 一鍵安裝包（使用目前伺服器設定）'}
                  </button>
                  <SubmitButton loading={busy === 'clientBundle' || busy === 'clientWindowsInstaller'} loadingText={busy === 'clientWindowsInstaller' ? '正在取得官方 MSI…' : '產生中…'}><Icon name="download" size={16} />下載部署封裝（使用目前伺服器設定）</SubmitButton>
                  {(saved === 'clientBundle' || saved === 'clientWindowsInstaller') && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}
                </div>
              </form>
              <Alert tone="info">
                Windows 包適用於 x64 Windows。請讓使用者先解壓 ZIP，再雙擊 <code>Install-RustDesk.cmd</code> 並接受 UAC；它會驗證官方 MSI、安裝 RustDesk、套用設定並開啟用戶端。它不設定固定遠端密碼，也不會重新編譯、重簽或變更 RustDesk 執行檔。
              </Alert>
            </div>
          </div>
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'security'}>
        <Card title="API Token" description="提供外部系統以程式化方式存取 API（查詢審計日誌、管理資源）。明文只在建立後顯示一次。">
          {newToken && <Alert tone="warning"><div className="stack"><strong>請立即複製 Token，關閉或重新整理後無法再次查看。</strong><div className="secret-block">{newToken}</div><button type="button" className="btn btn--sm" onClick={async () => { await navigator.clipboard.writeText(newToken); setCopied(true); }}><Icon name="copy" size={14} />{copied ? '已複製' : '複製 Token'}</button></div></Alert>}
          <form onSubmit={createToken} className="stack" style={{ marginBottom: 'var(--space-4)' }}>
            <div className="row">
              <Field label="Token 名稱" value={tokenName} onChange={(e) => setTokenName(e.target.value)} placeholder="例如：SIEM 匯入" required />
              <Field label="到期時間（選填）" value={tokenExpiry} onChange={(e) => setTokenExpiry(e.target.value)} type="datetime-local" hint="留空 = 永不過期" />
              <div className="form-actions"><SubmitButton loading={busy === 'apiToken'} loadingText="建立中…">建立 Token</SubmitButton></div>
            </div>
            <div>
              <span className="field__label">權限</span>
              {permCatalog.groups.length === 0
                ? <p className="text-muted text-sm">無法讀取權限目錄。</p>
                : <PermissionGrid
                    catalog={permCatalog}
                    selected={tokenPerms}
                    onToggle={(k) => setTokenPerms((prev) => {
                      const next = new Set(prev);
                      if (next.has(k)) next.delete(k); else next.add(k);
                      return next;
                    })}
                  />}
              <p className="text-muted text-sm">未勾選 = 僅可查詢審計日誌（向後相容）。</p>
            </div>
          </form>
          {tokens.length === 0 ? <p className="text-muted text-sm">尚未建立 API Token。</p> : <div className="table-wrap"><table className="table"><caption className="sr-only">API Token 清單</caption><thead><tr><th scope="col">名稱</th><th scope="col">權限</th><th scope="col">到期</th><th scope="col">建立時間</th><th scope="col">上次使用</th><th scope="col" className="table__actions">操作</th></tr></thead><tbody>
            {tokens.map((token) => <tr key={token.guid}><td>{token.name}</td><td className="table__time">{token.permissions ? <span className="text-muted text-sm">{token.permissions.split(',').join('、')}</span> : <span className="text-muted text-sm">唯讀稽核</span>}</td><td className="table__time">{token.expires_at ? formatDateTime(token.expires_at, timezone) : <span className="text-muted">永不過期</span>}</td><td className="table__time">{formatDateTime(token.created_at, timezone)}</td><td className="table__time">{token.last_used_at ? formatDateTime(token.last_used_at, timezone) : '尚未使用'}</td><td className="table__actions"><button type="button" className="btn btn--sm btn--danger" onClick={() => deleteToken(token)}><Icon name="trash" size={14} />刪除</button></td></tr>)}
          </tbody></table></div>}
        </Card>
          </SettingsCategoryGroup>

          <SettingsCategoryGroup active={activeCategory === 'maintenance'}>
        <Card title="設定備份 / 還原" description="匯出所有「設定層」（settings、管理角色、策略、控制角色、告警規則）為 JSON；還原採冪等 upsert，不刪既有資料，不含使用者/設備/通訊錄等業務資料。">
          <div className="stack">
            <div className="form-actions">
              <button
                type="button"
                className="btn"
                onClick={async () => {
                  setError('');
                  try {
                    const blob = await api.exportSettings();
                    const url = URL.createObjectURL(blob);
                    const a = document.createElement('a');
                    a.href = url;
                    a.download = 'rustdesk-settings-backup.json';
                    a.click();
                    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
                  } catch (err) {
                    setError(err instanceof Error ? err.message : '匯出設定失敗');
                  }
                }}
              >
                <Icon name="download" size={16} />下載設定備份
              </button>
            </div>
            <div className="field">
              <span className="field__label">還原設定</span>
              <input
                type="file"
                accept="application/json"
                className="input"
                onChange={async (e) => {
                  const file = e.target.files?.[0];
                  if (!file) return;
                  if (!confirm('還原會以備份內容覆寫現有設定（upsert，不刪除資料）。確定繼續？')) {
                    e.target.value = '';
                    return;
                  }
                  setError('');
                  try {
                    const text = await file.text();
                    const body = JSON.parse(text);
                    const resp = await api.importSettings(body);
                    setSavedText(`已還原：設定 ${resp.imported.settings}、角色 ${resp.imported.admin_roles}、策略 ${resp.imported.strategies}、控制角色 ${resp.imported.control_roles}、告警規則 ${resp.imported.alarm_rules}`);
                    setSaved('backup');
                    setTimeout(() => setSaved((cur) => (cur === 'backup' ? null : cur)), 6000);
                    await load();
                  } catch (err) {
                    setError(err instanceof Error ? err.message : '還原失敗，請確認檔案格式');
                  }
                  e.target.value = '';
                }}
              />
              <p className="field__hint">選擇先前匯出的備份檔還原；建議先下載當前設定作為保險。</p>
            </div>
            {saved === 'backup' && <span className="badge badge--success"><Icon name="check" size={13} />{savedText}</span>}
          </div>
        </Card>
          </SettingsCategoryGroup>
        </section>
      </div>
    </>
  );
}
