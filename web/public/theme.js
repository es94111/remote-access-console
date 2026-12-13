// 在 CSS/JS bundle 載入前套用主題，避免深色使用者看到白底閃爍。
// 外部檔案（非內嵌腳本），與 CSP script-src 'self' 相容（review2-C N-02）。
try {
  var t = localStorage.getItem('rustdesk-admin-theme');
  if (t === 'light' || t === 'dark') document.documentElement.setAttribute('data-theme', t);
} catch (e) {}
