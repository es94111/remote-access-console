#!/usr/bin/env bash
# 下載/建置 RustDesk Web 用戶端（瀏覽器版），放到 web/webclient/ 供 nginx 以 /web 服務。
#
# 官方 Web 用戶端沒有獨立的 release 資產，需從 rustdesk/rustdesk 原始碼以 Flutter 建置：
#   cd rustdesk
#   flutter build web --release
#   輸出在 build/web/，把內容複製到本專案的 web/webclient/。
#
# 本腳本提供兩種方式：
#   1. 若已在本機建置好（RUSTDESK_WEB_BUILD 指向 build/web），直接複製。
#   2. 否則印出建置指引。
#
# 用法：
#   RUSTDESK_WEB_BUILD=/path/to/rustdesk/build/web ./scripts/fetch-web-client.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="$ROOT/web/webclient"

if [[ -n "${RUSTDESK_WEB_BUILD:-}" && -d "$RUSTDESK_WEB_BUILD" ]]; then
    echo "複製 Web 用戶端從 $RUSTDESK_WEB_BUILD → $DEST"
    rm -rf "$DEST"
    cp -r "$RUSTDESK_WEB_BUILD" "$DEST"
    # AGPL-3.0：Web 用戶端為 rustdesk 原始碼建置產物，散布/提供網路存取時
    # 須附授權通知與對應原始碼取得方式。自動附上通知與授權全文，
    # 原始碼另由後台合規頁 /api/compliance 提供下載。
    cat > "$DEST/AGPL-NOTICE.txt" <<'NOTICE'
本 Web 用戶端由 AGPL-3.0 授權的 RustDesk 用戶端原始碼建置
（https://github.com/rustdesk/rustdesk）。
授權全文見同目錄 AGPL-3.0.txt；對應原始碼（patch、上游鎖定 revision、
建置腳本）可由本系統後台合規頁 /api/compliance 下載。
本系統為非官方專案，未獲 RustDesk / Purslane Tech Pte. Ltd. 背書；
RustDesk 為其商標。
NOTICE
    cp "$ROOT/api/src/compliance/AGPL-3.0.txt" "$DEST/AGPL-3.0.txt"
    echo "完成。重新建置 web 映像後，瀏覽器可經 https://<domain>/web 存取 Web 用戶端。"
    echo "已附 AGPL 通知（webclient/AGPL-NOTICE.txt 與 AGPL-3.0.txt）；對應原始碼由 /api/compliance 提供。"
    exit 0
fi

cat <<'EOF'
未指定 RUSTDESK_WEB_BUILD，或路徑不存在。

RustDesk Web 用戶端需從原始碼建置（官方無獨立 release 資產）：

  git clone https://github.com/rustdesk/rustdesk.git
  cd rustdesk
  flutter build web --release     # 需安裝 Flutter SDK
  # 輸出在 build/web/

然後執行：
  RUSTDESK_WEB_BUILD=/path/to/rustdesk/build/web ./scripts/fetch-web-client.sh

建置完成後，重新建置 web 映像（docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build web），
瀏覽器即可經 https://<domain>/web 使用 Web 用戶端。
EOF
exit 1
