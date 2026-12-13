#!/usr/bin/env bash
# Docker Compose 部署還原：把 scripts/backup-compose.sh 產生的備份
# 還原到目前目錄（全新目錄或 --force 覆寫既有部署），匯入 MySQL 後啟動全部服務。
# 用法：
#   scripts/restore-compose.sh <rustdesk-backup-*.tar.gz> [--force]
# 受管模式（備份時疊加了多個 compose 檔）還原時也要帶相同的 COMPOSE_FILES。
#
# 信任邊界（重要）：備份內含 compose 檔、.env 與 SQL，還原等同執行
# 備份作者指定的映像與資料庫內容。下列防護（外層校驗、tar 路徑白名單、
# manifest 全集比對、特殊檔案拒絕）只能防路徑跳脫與傳輸損壞，
# 不能讓不受信任的備份變安全。只能還原自己產生、且來源可驗證
# （加密＋簽章或校驗值另存密碼管理器比對）的備份。
set -euo pipefail
umask 077

ARCHIVE="${1:-}"
FORCE=0
[ "${2:-}" = "--force" ] && FORCE=1
if [ -z "$ARCHIVE" ] || [ ! -f "$ARCHIVE" ]; then
  echo "用法：scripts/restore-compose.sh <備份檔.tar.gz> [--force]" >&2
  exit 1
fi
echo "警告：只能還原完全受信任的備份（內含 compose/.env/SQL，等同執行其內容）。"

# 既有部署保護：已有 .env 或 MySQL 資料時，必須明示 --force 才覆寫。
if [ "$FORCE" != 1 ]; then
  if [ -e .env ] || [ -L .env ] || { [ -d data/mysql ] && [ -n "$(ls -A data/mysql 2>/dev/null)" ]; }; then
    echo "目前目錄已有部署（.env 或 data/mysql 非空）。" >&2
    echo "還原會覆寫設定並匯入資料庫；確定要覆寫請加 --force，" >&2
    echo "或改在全新目錄執行（遷移主機的建議做法）。" >&2
    exit 1
  fi
fi
# 目標目錄既有符號連結可能把寫入導向部署目錄之外，一律拒絕。
# （git clone 的全新目錄不含符號連結；.git 內部不檢查。）
EXISTING_LINKS="$(find . -path ./.git -prune -o -type l -print 2>/dev/null | head -5)"
if [ -n "$EXISTING_LINKS" ]; then
  echo "目標目錄含符號連結，拒絕還原（避免寫穿到部署目錄之外）：" >&2
  echo "$EXISTING_LINKS" >&2
  exit 1
fi

# 外層校驗：校驗檔必須恰好驗證本備份檔；缺校驗檔須明示放行。
if [ -f "$ARCHIVE.sha256" ]; then
  EXPECTED="$(basename "$ARCHIVE")"
  LISTED="$(awk '{print $2}' "$ARCHIVE.sha256" | sed 's/^\*//')"
  if [ "$LISTED" != "$EXPECTED" ]; then
    echo "校驗檔列出的檔案（$LISTED）與備份檔（$EXPECTED）不符，中止" >&2; exit 1
  fi
  ( cd "$(dirname "$ARCHIVE")" && sha256sum -c "$(basename "$ARCHIVE").sha256" >/dev/null ) || {
    echo "備份檔 SHA-256 校驗失敗，檔案可能損壞或被竄改，中止" >&2; exit 1; }
  echo "備份檔 SHA-256 校驗通過"
elif [ "${RESTORE_ALLOW_UNVERIFIED:-0}" = 1 ]; then
  echo "警告：無外層校驗檔，依 RESTORE_ALLOW_UNVERIFIED=1 繼續。" >&2
else
  echo "找不到 $ARCHIVE.sha256，無法驗證備份完整性，中止。" >&2
  echo "若已以其他方式驗證來源（簽章/校驗值比對），可設 RESTORE_ALLOW_UNVERIFIED=1。" >&2
  exit 1
fi

STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT
# 先把備份複製進私有 staging，之後驗證與解壓同一份，避免 TOCTOU 換檔。
cp "$ARCHIVE" "$STAGING/archive.tar.gz"
ARCHIVE="$STAGING/archive.tar.gz"

# tar 路徑白名單檢查：拒絕絕對路徑、.. 跳脫與格式外路徑。
while IFS= read -r entry; do
  case "$entry" in
    /*|*../*|../*|*..\\*)
      echo "備份檔含不安全路徑：$entry，中止" >&2; exit 1 ;;
    ./|./mysql.sql|./metadata.txt|./MANIFEST.sha256|\
    ./files/|./files/.env|./files/docker-compose*.yml|\
    ./files/data/|./files/data/hbbs|./files/data/hbbs/*|\
    ./files/data/recordings|./files/data/recordings/*|\
    ./files/data/managed-builds|./files/data/managed-builds/*|\
    ./files/data/caddy-data|./files/data/caddy-data/*|\
    ./files/data/caddy-config|./files/data/caddy-config/*|\
    ./files/deploy|./files/deploy/|./files/deploy/compose|\
    ./files/deploy/compose/|./files/deploy/compose/Caddyfile)
      ;;
    *)
      echo "備份檔含非預期路徑：$entry，中止（格式不符或遭竄改）" >&2; exit 1 ;;
  esac
done <<EOF
$(tar -tzf "$ARCHIVE")
EOF
# 只接受一般檔案與目錄：連結、FIFO、裝置檔一律拒絕。
if tar -tvzf "$ARCHIVE" | grep -qv '^[d-]'; then
  echo "備份檔含連結/FIFO/裝置檔等特殊條目，中止" >&2; exit 1
fi

mkdir "$STAGING/extracted"
tar -xzf "$ARCHIVE" -C "$STAGING/extracted" --no-same-owner --no-same-permissions
chmod 700 "$STAGING" "$STAGING/extracted"
EXTRACTED="$STAGING/extracted"
[ -s "$EXTRACTED/mysql.sql" ] && [ -f "$EXTRACTED/files/.env" ] || {
  echo "備份檔缺少 mysql.sql 或 files/.env，格式不符，中止" >&2; exit 1; }
[ -s "$EXTRACTED/files/data/hbbs/id_ed25519" ] && \
[ -s "$EXTRACTED/files/data/hbbs/id_ed25519.pub" ] || {
  echo "備份檔缺少 hbbs 金鑰，還原後用戶端將全數需更新 Key，中止" >&2; exit 1; }
grep -q "CREATE TABLE" "$EXTRACTED/mysql.sql" || {
  echo "mysql.sql 不含 CREATE TABLE，疑似不完整備份，中止" >&2; exit 1; }

echo "驗證備份內容完整性（MANIFEST.sha256 全集比對）…"
( cd "$EXTRACTED" && sha256sum -c MANIFEST.sha256 >/dev/null ) || {
  echo "備份內容校驗失敗，中止" >&2; exit 1; }
# manifest 必須涵蓋解出的全部檔案（MANIFEST 本身除外），多塞的檔案也要攔。
ACTUAL="$(cd "$EXTRACTED" && find . -type f ! -name MANIFEST.sha256 | sort)"
LISTED="$(sed 's/^[^ ]* [ *]//' "$EXTRACTED/MANIFEST.sha256" | sort)"
if [ "$ACTUAL" != "$LISTED" ]; then
  echo "備份內容與 MANIFEST 清單不一致（有未列入校驗的檔案），中止" >&2
  diff <(echo "$LISTED") <(echo "$ACTUAL") >&2 || true
  exit 1
fi
# metadata 只印可列印字元，避免 ANSI escape 污染終端/log。
[ -f "$EXTRACTED/metadata.txt" ] && \
  tr -cd '\11\12\40-\176' < "$EXTRACTED/metadata.txt" | sed 's/^/  /'

# shellcheck disable=SC2206
COMPOSE_FILES=(${COMPOSE_FILES:-docker-compose.yml})
for f in "${COMPOSE_FILES[@]}"; do
  [ -f "$EXTRACTED/files/$f" ] || {
    echo "備份內缺少 compose 檔 $f（COMPOSE_FILES 與備份時不一致？），中止" >&2; exit 1; }
  if [ -f "$f" ] && ! cmp -s "$f" "$EXTRACTED/files/$f"; then
    echo "注意：$f 與備份內的版本不同，將以備份版本覆寫。"
    echo "      若這是升級失敗還原且想保留新版映像標籤，請還原後手動改回。"
  fi
done

command -v docker >/dev/null || { echo "需要 docker" >&2; exit 1; }
COMPOSE=(docker compose)
for f in "${COMPOSE_FILES[@]}"; do COMPOSE+=(-f "$f"); done

# --force 覆寫既有部署：先以「舊」設定停機並快照現況設定，再寫入。
if [ "$FORCE" = 1 ] && [ -f .env ]; then
  SNAPSHOT="pre-restore-backup-$(date +%Y%m%d-%H%M%S)"
  mkdir -p "$SNAPSHOT" && chmod 700 "$SNAPSHOT"
  cp -a .env "$SNAPSHOT/" 2>/dev/null || true
  for f in "${COMPOSE_FILES[@]}"; do cp -a "$f" "$SNAPSHOT/" 2>/dev/null || true; done
  echo "現況設定已快照至 $SNAPSHOT（不含資料庫；完整退路請先跑 backup-compose.sh）"
  "${COMPOSE[@]}" down || true
fi

echo "還原設定與檔案資料…"
cp -a "$EXTRACTED/files/." .
chmod 600 .env data/hbbs/id_ed25519
mkdir -p data/geoip data/recordings
# API 自 v0.21.0 以 uid 65532 執行；以 root 還原時直接修正擁有者，
# 非 root 時印出需手動執行的指令（錄影/建置產物寫入需要）。
if [ "$(id -u)" = 0 ]; then
  chown -R 65532:65532 data/geoip data/recordings data/managed-builds 2>/dev/null || true
else
  echo "提醒：請執行 sudo chown -R 65532:65532 ./data/geoip ./data/recordings ./data/managed-builds（目錄不存在可忽略）"
fi

echo "啟動 MySQL 並匯入備份…"
"${COMPOSE[@]}" up -d mysql
# 等 MySQL 真正就緒：初始化期間的暫時 server（skip-networking）也能
# 以 socket ping 通，compose healthcheck 會誤判 healthy，之後正式
# server 重啟空窗匯入即失敗。改以 TCP SELECT 1 連續成功 3 次為準。
MYSQL_READY=0
CONSECUTIVE=0
for _ in $(seq 1 90); do
  if "${COMPOSE[@]}" exec -T mysql sh -c \
      'MYSQL_PWD="$MYSQL_ROOT_PASSWORD" mysql --protocol=TCP -h 127.0.0.1 -u root -e "SELECT 1"' \
      >/dev/null 2>&1; then
    CONSECUTIVE=$((CONSECUTIVE + 1))
    if [ "$CONSECUTIVE" -ge 3 ]; then
      MYSQL_READY=1
      break
    fi
  else
    CONSECUTIVE=0
  fi
  sleep 2
done
[ "$MYSQL_READY" = 1 ] || {
  echo "MySQL 未在時限內就緒，中止（服務保持啟動供除錯）" >&2
  echo "若是 --force 還原且備份的 MySQL 密碼與既有 data/mysql 初始化密碼不同，" >&2
  echo "請改在全新目錄還原，或先移走舊 data/mysql 再還原。" >&2
  exit 1; }

# 匯入前先重建目標資料庫，確保是「還原」而非與既有表合併
# （新版新增的表/token 不會殘留）。庫名取自容器環境，僅允許安全字元。
DB_NAME="$("${COMPOSE[@]}" exec -T mysql sh -c 'printf %s "$MYSQL_DATABASE"')"
case "$DB_NAME" in
  ''|*[!A-Za-z0-9_]*)
    echo "MYSQL_DATABASE 含不安全字元：$DB_NAME，中止" >&2; exit 1 ;;
esac
"${COMPOSE[@]}" exec -T mysql sh -c \
  "MYSQL_PWD=\"\$MYSQL_ROOT_PASSWORD\" exec mysql -u root -e \
   'DROP DATABASE IF EXISTS \`$DB_NAME\`; CREATE DATABASE \`$DB_NAME\` \
    CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;'"
"${COMPOSE[@]}" exec -T mysql sh -c \
  'MYSQL_PWD="$MYSQL_ROOT_PASSWORD" exec mysql -u root "$MYSQL_DATABASE"' \
  < "$EXTRACTED/mysql.sql"
echo "MySQL 匯入完成"

echo "啟動全部服務…"
"${COMPOSE[@]}" up -d

echo "等待 API 健康檢查（http://127.0.0.1:21114/api/health）…"
for _ in $(seq 1 60); do
  if curl -fsS http://127.0.0.1:21114/api/health >/dev/null 2>&1; then
    curl -fsS http://127.0.0.1:21114/api/health; echo
    echo "還原完成。請接著依 docs/UPGRADE_BACKUP_RESTORE.md 做還原後檢查："
    echo "  1. 以原管理員帳號登入後台（env 的 ADMIN_PASS 只在無管理員時種子）"
    echo "  2. 確認 hbbs 公鑰未變：sha256sum data/hbbs/id_ed25519.pub"
    echo "  3. 確認使用者/設備/通訊錄/錄影筆數與備份前一致"
    echo "  4. 備份檔若曾離開受控環境，依文件輪換密鑰與密碼"
    exit 0
  fi
  sleep 2
done
echo "API 未在時限內通過健康檢查，請看 docker compose logs api" >&2
exit 1
