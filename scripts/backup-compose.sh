#!/usr/bin/env bash
# Docker Compose 部署備份：MySQL 邏輯備份 + hbbs 金鑰 + .env + 錄影/建置產物。
# 用法（在部署目錄執行，該目錄須含 docker-compose.yml 與 .env）：
#   scripts/backup-compose.sh [輸出目錄，預設 ./backups]
# 受管模式（疊加多個 compose 檔）：
#   COMPOSE_FILES="docker-compose.yml docker-compose.build.yml docker-compose.managed.yml" \
#     scripts/backup-compose.sh
# 嚴格一致性（升級前建議）：STOP_API=1 會先停 api、hbbs、hbbr，
# 備份後自動啟回，避免備份期間有新錄影/建置產物/hbbs SQLite 寫入。
# 代價是備份期間遠端連線中斷，請安排維護窗口。
#
# 產物含 .env 密鑰、hbbs 私鑰與全部業務資料：檔案權限 600，
# 離開本機前必須加密並簽章（見 docs/UPGRADE_BACKUP_RESTORE.md）。
set -euo pipefail
umask 077

OUT_DIR="${1:-./backups}"
# shellcheck disable=SC2206
COMPOSE_FILES=(${COMPOSE_FILES:-docker-compose.yml})
COMPOSE=(docker compose)
for f in "${COMPOSE_FILES[@]}"; do
  [ -f "$f" ] && [ ! -L "$f" ] || {
    echo "compose 檔不存在或是符號連結：$f（請在部署目錄執行）" >&2; exit 1; }
  COMPOSE+=(-f "$f")
done
[ -f .env ] && [ ! -L .env ] || {
  echo ".env 不存在或是符號連結（請在部署目錄執行）" >&2; exit 1; }
command -v docker >/dev/null || { echo "需要 docker" >&2; exit 1; }
[ -s data/hbbs/id_ed25519 ] && [ -s data/hbbs/id_ed25519.pub ] || {
  echo "找不到 data/hbbs/id_ed25519(.pub)：hbbs 尚未啟動產生金鑰，或不在部署目錄。" >&2
  echo "缺少此金鑰的備份還原後，所有用戶端都必須更新 Key，故中止。" >&2
  exit 1
}

mkdir -p "$OUT_DIR"
chmod 700 "$OUT_DIR" 2>/dev/null || true
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
# 防止 cron 重疊執行互踩同一備份檔。
if command -v flock >/dev/null; then
  exec 9>"$OUT_DIR/.backup.lock"
  flock -n 9 || { echo "已有備份正在執行，中止" >&2; exit 1; }
fi
STAMP="$(date +%Y%m%d-%H%M%S)"
ARCHIVE="$OUT_DIR/rustdesk-backup-$STAMP.tar.gz"
[ ! -e "$ARCHIVE" ] && [ ! -L "$ARCHIVE" ] || {
  echo "備份檔已存在：$ARCHIVE" >&2; exit 1; }

STAGING="$(mktemp -d)"
TMP_ARCHIVE="$(mktemp "$OUT_DIR/.rustdesk-backup-$STAMP.XXXXXX")"
SERVICES_STOPPED=0
cleanup() {
  local rc=$?
  rm -rf "$STAGING"
  # 未完成的備份不留在最終檔名下，避免被誤認為完整備份。
  [ -n "${TMP_ARCHIVE:-}" ] && rm -f "$TMP_ARCHIVE"
  if [ "$SERVICES_STOPPED" = 1 ]; then
    if ! "${COMPOSE[@]}" start api hbbs hbbr >/dev/null 2>&1; then
      echo "錯誤：服務自動啟回失敗，請手動執行 docker compose start api hbbs hbbr" >&2
      exit 1
    fi
  fi
  exit "$rc"
}
trap cleanup EXIT

if [ "${STOP_API:-0}" = 1 ]; then
  echo "STOP_API=1：先停止 api、hbbs、hbbr 以取得一致快照…"
  SERVICES_STOPPED=1
  "${COMPOSE[@]}" stop api hbbs hbbr
fi

mkdir -p "$STAGING/files/data"

echo "備份 MySQL（邏輯備份，--single-transaction）…"
# 密碼只在容器內由環境變數讀取，不進主機 argv / log。
"${COMPOSE[@]}" exec -T mysql sh -c \
  'MYSQL_PWD="$MYSQL_ROOT_PASSWORD" exec mysqldump -u root \
     --single-transaction --routines --triggers --events --hex-blob \
     --set-gtid-purged=OFF "$MYSQL_DATABASE"' > "$STAGING/mysql.sql"
[ -s "$STAGING/mysql.sql" ] || { echo "mysqldump 產出為空，中止" >&2; exit 1; }
grep -q "CREATE TABLE" "$STAGING/mysql.sql" || {
  echo "mysqldump 產出不含 CREATE TABLE，疑似備份不完整，中止" >&2; exit 1; }
tail -5 "$STAGING/mysql.sql" | grep -q "Dump completed" || {
  echo "mysqldump 產出缺完成標記，疑似截斷，中止" >&2; exit 1; }

copy_if_exists() {
  # 錄影檔（uid 65532、600）與 hbbs 私鑰（root）需 root 讀取權限；
  # 讀不到就明確報錯，不要產出缺檔的「成功」備份。
  # $1 = 相對路徑（檔案或目錄）；保留相對路徑複製到 files/ 下
  if [ -e "$1" ] || [ -L "$1" ]; then
    if [ -L "$1" ]; then
      echo "拒絕備份符號連結：$1（請改為實際檔案/目錄後再備份）" >&2; exit 1
    fi
    mkdir -p "$STAGING/files/$(dirname "$1")"
    cp -a "$1" "$STAGING/files/$1" || {
      echo "複製 $1 失敗（權限不足？錄影/hbbs 金鑰需 root，請以 sudo 執行備份）" >&2
      exit 1; }
    echo "  已納入 $1"
  fi
}

echo "複製設定與檔案資料…"
copy_if_exists .env
for f in "${COMPOSE_FILES[@]}"; do copy_if_exists "$f"; done
copy_if_exists data/hbbs
copy_if_exists data/recordings
copy_if_exists data/managed-builds
copy_if_exists data/caddy-data
copy_if_exists data/caddy-config
copy_if_exists deploy/compose/Caddyfile
# GeoIP mmdb 可重新下載，不納入備份（見文件備份清單）。

# 特殊檔案（符號連結/FIFO/裝置檔）會使備份不可還原或卡死，打包前攔截。
SPECIAL="$(find "$STAGING" ! -type f ! -type d -print | head -5)"
if [ -n "$SPECIAL" ]; then
  echo "備份內容含非一般檔案（符號連結/FIFO/裝置檔），中止：" >&2
  echo "$SPECIAL" >&2
  exit 1
fi
# 密鑰檔權限正規化：即使來源是 644，備份內也收斂為 600。
chmod 600 "$STAGING/files/.env" "$STAGING/files/data/hbbs/id_ed25519"

{
  echo "created_at_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "compose_files=${COMPOSE_FILES[*]}"
  echo "stop_api=${STOP_API:-0}"
  if git rev-parse HEAD >/dev/null 2>&1; then
    echo "git_head=$(git rev-parse HEAD)"
  fi
  echo "images:"
  "${COMPOSE[@]}" config --images 2>/dev/null | sort -u | sed 's/^/  /' || true
} > "$STAGING/metadata.txt"

# 完整性清單：還原時逐檔驗證，偵測傳輸損壞或竄改。
( cd "$STAGING" && find . -type f ! -name MANIFEST.sha256 -print0 \
    | sort -z | xargs -0 sha256sum > MANIFEST.sha256 )

# 先寫暫存檔、成功後原子 rename，避免部分備份佔用最終檔名，
# 也避免預置符號連結把密鑰寫到其他位置。
tar -czf "$TMP_ARCHIVE" -C "$STAGING" .
chmod 600 "$TMP_ARCHIVE"
mv "$TMP_ARCHIVE" "$ARCHIVE"
TMP_ARCHIVE=""
( cd "$OUT_DIR" && sha256sum "$(basename "$ARCHIVE")" > "$(basename "$ARCHIVE").sha256" )
chmod 600 "$ARCHIVE.sha256"

echo "備份完成：$ARCHIVE"
echo "校驗檔：  $ARCHIVE.sha256"
echo "警告：此檔含密鑰與全部業務資料。請加密並簽章後再離開本機，並確認權限為 600。"
