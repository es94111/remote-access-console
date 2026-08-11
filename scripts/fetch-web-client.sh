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
    echo "完成。重新建置 web 映像後，瀏覽器可經 https://<domain>/web 存取 Web 用戶端。"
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
