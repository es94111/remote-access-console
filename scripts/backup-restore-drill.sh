#!/usr/bin/env bash
# 備份→銷毀→還原演練（可重跑）：以 docker-compose.yml 起一套全新部署，
# 灌入代表性資料（使用者/群組/設備/通訊錄/品牌/錄影/建置產物/審計），
# 用 scripts/backup-compose.sh 備份、完整銷毀資料目錄、
# 用 scripts/restore-compose.sh 還原到全新目錄，再驗證資料與登入功能。
#
# 用法：
#   scripts/backup-restore-drill.sh
#   API_IMAGE=rustdesk-api:ci WEB_IMAGE=rustdesk-web:ci scripts/backup-restore-drill.sh
# 環境變數：
#   API_IMAGE / WEB_IMAGE  要演練的映像（預設 compose 檔的預設標籤）
#   KEEP_WORK=1            保留暫存工作目錄供除錯（預設結束即刪除）
#
# 注意：compose 使用固定 container_name 與固定埠（21114-21117、8080），
# 演練主機上不可同時有另一套本專案部署在跑。演練密鑰皆為隨機產生的
# 一次性測試值，不會印到 log，結束後隨暫存目錄刪除。
set -euo pipefail
umask 077

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
command -v docker >/dev/null || { echo "需要 docker" >&2; exit 1; }
command -v python3 >/dev/null || { echo "需要 python3" >&2; exit 1; }
command -v openssl >/dev/null || { echo "需要 openssl" >&2; exit 1; }

# 錄影檔由 api（uid 65532）以 600 寫入、hbbs 私鑰為 root 擁有，
# 備份/還原與雜湊比對需 root 讀取權限（正式環境同，見文件）。
SUDO=""
if [ "$(id -u)" != 0 ] && sudo -n true 2>/dev/null; then SUDO="sudo"; fi
WORK="$(mktemp -d)"
# 唯一 compose 專案名：避免 cleanup 的 down 誤停同名目錄的正式部署。
export COMPOSE_PROJECT_NAME="rustdesk-drill-$$-$RANDOM"
DEPLOY="$WORK/deploy"
RESTORED="$WORK/restored"
BACKUPS="$WORK/backups"
mkdir -p "$DEPLOY" "$RESTORED" "$BACKUPS"

cleanup() {
  ( cd "$DEPLOY" 2>/dev/null && docker compose down -v >/dev/null 2>&1 ) || true
  ( cd "$RESTORED" 2>/dev/null && docker compose down -v >/dev/null 2>&1 ) || true
  if [ "${KEEP_WORK:-0}" = 1 ]; then
    echo "KEEP_WORK=1，工作目錄保留於 $WORK"
  else
    # MySQL/hbbs 容器以 root 寫入的檔案，主機使用者可能刪不掉；用容器清。
    docker run --rm -v "$WORK:/work" alpine:3.22 \
      sh -c 'rm -rf /work/deploy /work/restored /work/backups' >/dev/null 2>&1 || true
    rm -rf "$WORK" 2>/dev/null || true
    if [ -e "$WORK" ]; then
      echo "錯誤：演練工作目錄清理失敗，含測試密鑰的檔案殘留於 $WORK，請手動刪除" >&2
    fi
  fi
}
trap cleanup EXIT

# --- 1. 全新部署 -----------------------------------------------------------
cp "$REPO_ROOT/docker-compose.yml" "$DEPLOY/"
ADMIN_PASS="Drill-$(openssl rand -hex 12)-1"
{
  echo "MYSQL_ROOT_PASSWORD=$(openssl rand -hex 24)"
  echo "MYSQL_DATABASE=rustdesk"
  echo "MYSQL_USER=rustdesk"
  echo "MYSQL_PASSWORD=$(openssl rand -hex 24)"
  echo "JWT_SECRET=$(openssl rand -hex 32)"
  echo "SECRET_ENCRYPTION_KEY=$(openssl rand -hex 32)"
  echo "ADMIN_USER=admin"
  echo "ADMIN_PASS=$ADMIN_PASS"
  echo "GEOIP_SOURCE=dbip"
  [ -n "${API_IMAGE:-}" ] && echo "API_IMAGE=$API_IMAGE"
  [ -n "${WEB_IMAGE:-}" ] && echo "WEB_IMAGE=$WEB_IMAGE"
} > "$DEPLOY/.env"
chmod 600 "$DEPLOY/.env"
mkdir -p "$DEPLOY/data/geoip" "$DEPLOY/data/recordings" "$DEPLOY/data/managed-builds"
# API 以 uid 65532 執行；演練環境直接放寬目錄權限（正式環境請 chown，見文件）。
chmod 777 "$DEPLOY/data/geoip" "$DEPLOY/data/recordings" "$DEPLOY/data/managed-builds"
# 代表性建置產物（受管模式的 data/managed-builds 內容）
head -c 4096 /dev/urandom > "$DEPLOY/data/managed-builds/drill-artifact.bin"
ARTIFACT_SHA="$(sha256sum "$DEPLOY/data/managed-builds/drill-artifact.bin" | cut -d' ' -f1)"

echo "== 啟動全新部署 =="
( cd "$DEPLOY" && docker compose up -d )

wait_health() {
  for _ in $(seq 1 90); do
    curl -fsS http://127.0.0.1:21114/api/health >/dev/null 2>&1 && return 0
    sleep 2
  done
  echo "API 健康檢查逾時" >&2
  ( cd "$1" && docker compose logs --tail 50 api ) >&2 || true
  return 1
}
wait_health "$DEPLOY"
curl -fsS http://127.0.0.1:21114/api/health; echo

# --- 2. 灌入代表性資料並記錄基準 -------------------------------------------
# 密碼經環境變數傳給 python，不進 argv。
export DRILL_ADMIN_PASS="$ADMIN_PASS"
seed_and_verify() {
  # $1 = seed|verify
  DRILL_MODE="$1" python3 - <<'PYEOF'
import json, os, sys, urllib.request

BASE = "http://127.0.0.1:21114"
MODE = os.environ["DRILL_MODE"]

def req(method, path, body=None, token=None, headers=None, raw=None):
    data = raw if raw is not None else (
        json.dumps(body).encode() if body is not None else None)
    r = urllib.request.Request(BASE + path, data=data, method=method)
    if body is not None:
        r.add_header("Content-Type", "application/json")
    if token:
        r.add_header("Authorization", "Bearer " + token)
    for k, v in (headers or {}).items():
        r.add_header(k, v)
    try:
        with urllib.request.urlopen(r, timeout=30) as resp:
            payload = resp.read()
            return resp.status, (json.loads(payload) if payload else {})
    except urllib.error.HTTPError as e:
        payload = e.read()
        try:
            return e.code, json.loads(payload)
        except Exception:
            return e.code, {"raw": payload.decode(errors="replace")}

def as_list(payload, *keys):
    if isinstance(payload, list):
        return payload
    for k in keys + ("data", "items"):
        if isinstance(payload.get(k), list):
            return payload[k]
    return []

def expect(cond, label, detail=""):
    print(("  ok  " if cond else "FAIL  ") + label + (f" {detail}" if detail and not cond else ""))
    if not cond:
        sys.exit(1)

status, login = req("POST", "/api/admin/login",
                    {"username": "admin", "password": os.environ["DRILL_ADMIN_PASS"]})
expect(status == 200 and login.get("access_token"), "管理員登入", str(login))
tok = login["access_token"]

if MODE == "seed":
    s, g = req("POST", "/api/admin/groups/users", {"name": "drill-user-group"}, tok)
    expect(s in (200, 201) and g.get("guid"), "建立使用者群組", str(g))
    s, dg = req("POST", "/api/admin/groups/devices", {"name": "drill-device-group"}, tok)
    expect(s in (200, 201) and dg.get("guid"), "建立設備群組", str(dg))
    s, u = req("POST", "/api/users",
               {"name": "drill-user", "password": "DrillUser-12345",
                "display_name": "演練使用者"}, tok)
    expect(s in (200, 201), "建立使用者", str(u))
    s, users_payload = req("GET", "/api/users", token=tok)
    guid = next(x["guid"] for x in as_list(users_payload, "users")
                if x["name"] == "drill-user")
    s, _ = req("POST", f"/api/users/{guid}/group", {"group_guid": g["guid"]}, tok)
    expect(s == 200, "指派使用者群組")
    s, d = req("POST", "/api/devices/cli",
               {"id": "987654321", "user_name": "drill-user",
                "device_group_name": "drill-device-group", "note": "drill"}, tok)
    expect(s == 200, "建立/指派設備", str(d))
    s, ab = req("POST", "/api/admin/ab", {"name": "drill-address-book"}, tok)
    expect(s in (200, 201) and ab.get("guid"), "建立共享通訊錄", str(ab))
    s, _ = req("POST", f"/api/ab/peer/add/{ab['guid']}",
               {"peer_id": "987654321", "alias": "drill-pc", "tags": ["drill"]}, tok)
    expect(s == 200, "通訊錄加入聯絡人")
    s, _ = req("POST", "/api/admin/settings/branding",
               {"app_name": "Drill Console", "keep_logo": True}, tok)
    expect(s == 200, "設定品牌名稱")
    # 加密儲存的設定密鑰（smtp_pass 以 SECRET_ENCRYPTION_KEY 加密存 DB）：
    # 還原後 configured 仍為 true，證明加密金鑰有正確帶走且可解密。
    s, _ = req("POST", "/api/admin/settings/smtp",
               {"provider": "smtp", "smtp_host": "smtp.example.com",
                "smtp_port": 587, "smtp_user": "drill@example.com",
                "smtp_pass": "drill-smtp-secret", "smtp_from": "drill@example.com"}, tok)
    expect(s == 200, "設定 SMTP（含加密密鑰）")
    s, _ = req("POST", "/api/admin/recordings/settings",
               {"enabled": True, "retention_days": 30,
                "max_file_bytes": 536870912, "quota_bytes": 10737418240}, tok)
    expect(s == 200, "啟用錄影儲存")
    mp4 = (16).to_bytes(4, "big") + b"ftypisom" + b"\x00" * 4 + os.urandom(2048)
    s, rec = req("POST", "/api/record", token=tok, raw=mp4, headers={
        "Content-Type": "video/mp4", "X-Recording-Peer-Id": "987654321",
        "X-Recording-Direction": "outgoing", "X-Recording-Filename": "drill.mp4"})
    expect(s == 201 and rec.get("sha256"), "上傳錄影", str(rec))
    print(f"  錄影 id={rec['id']} sha256={rec['sha256'][:16]}…")

# seed 與 verify 共用的完整性檢查
s, users_payload = req("GET", "/api/users", token=tok)
users = as_list(users_payload, "users")
names = {x["name"] for x in users}
expect({"admin", "drill-user"} <= names, "使用者清單含 admin 與 drill-user", str(names))
s, devices = req("GET", "/api/devices", token=tok)
dev_list = as_list(devices, "devices")
expect(any(str(x.get("id") or x.get("guid")) == "987654321" for x in dev_list),
       "設備清單含 987654321", str(devices)[:200])
s, abs_ = req("GET", "/api/admin/ab/all", token=tok)
ab_list = as_list(abs_, "address_books", "profiles")
expect(any(x.get("name") == "drill-address-book" for x in ab_list),
       "共享通訊錄存在", str(abs_)[:200])
s, smtp = req("GET", "/api/admin/settings/smtp", token=tok)
expect(smtp.get("configured") is True, "SMTP 加密密鑰可解密（configured）", str(smtp))
s, brand = req("GET", "/api/branding")
expect(brand.get("app_name") == "Drill Console", "品牌名稱正確", str(brand))
s, recs = req("GET", "/api/admin/recordings", token=tok)
rec_list = as_list(recs, "recordings")
expect(len(rec_list) == 1, "錄影紀錄恰 1 筆", str(recs)[:200])
s, audits = req("GET", "/api/audits/console?limit=50", token=tok)
expect(len(audits.get("logs", [])) > 0, "主控台審計有紀錄")
# 一般使用者登入（還原後密碼雜湊仍可用）
s, ulogin = req("POST", "/api/login",
                {"username": "drill-user", "password": "DrillUser-12345",
                 "id": "987654321", "uuid": "ZHJpbGw=", "type": "account"})
expect(s == 200 and ulogin.get("access_token"), "一般使用者用戶端登入", str(ulogin)[:200])
print(f"  {MODE} 驗證通過：users={len(users)} devices={len(dev_list)} "
      f"recordings={len(rec_list)} audits={len(audits.get('logs', []))}")
PYEOF
}

echo "== 灌入代表性資料 =="
seed_and_verify seed
HBBS_PUB_SHA="$($SUDO sha256sum "$DEPLOY/data/hbbs/id_ed25519.pub" | cut -d' ' -f1)"
RECORDING_SHA="$(cd "$DEPLOY/data/recordings" && $SUDO sha256sum ./* | cut -d' ' -f1)"
echo "  hbbs 公鑰 sha256=${HBBS_PUB_SHA:0:16}… 錄影檔 sha256=${RECORDING_SHA:0:16}…"

# --- 3. 備份 ----------------------------------------------------------------
echo "== 備份（STOP_API=1 一致快照） =="
( cd "$DEPLOY" && $SUDO env COMPOSE_PROJECT_NAME="$COMPOSE_PROJECT_NAME" STOP_API=1 "$REPO_ROOT/scripts/backup-compose.sh" "$BACKUPS" )
wait_health "$DEPLOY"
echo "  ok  備份後服務已啟回"
ARCHIVE="$(ls "$BACKUPS"/rustdesk-backup-*.tar.gz)"
[ "$(stat -c %a "$ARCHIVE")" = 600 ] || { echo "備份檔權限不是 600" >&2; exit 1; }
echo "  備份檔權限 600 確認"

# --- 4. 銷毀 ----------------------------------------------------------------
echo "== 銷毀原部署（容器 + 全部資料目錄） =="
( cd "$DEPLOY" && docker compose down -v )
docker run --rm -v "$DEPLOY:/deploy" alpine:3.22 \
  sh -c 'rm -rf /deploy/data /deploy/.env'
[ ! -e "$DEPLOY/data" ] && echo "  原資料目錄已銷毀"

# --- 5. 還原到全新目錄 -------------------------------------------------------
echo "== 還原到全新目錄 =="
cp "$REPO_ROOT/docker-compose.yml" "$RESTORED/"
# 還原腳本會以備份內的 compose 檔覆寫；映像標籤經 .env 的 API_IMAGE/WEB_IMAGE 保留。
( cd "$RESTORED" && $SUDO env COMPOSE_PROJECT_NAME="$COMPOSE_PROJECT_NAME" "$REPO_ROOT/scripts/restore-compose.sh" "$ARCHIVE" )
wait_health "$RESTORED"

echo "== 還原後驗證 =="
seed_and_verify verify
[ "$($SUDO sha256sum "$RESTORED/data/hbbs/id_ed25519.pub" | cut -d' ' -f1)" = "$HBBS_PUB_SHA" ] \
  || { echo "hbbs 公鑰不一致" >&2; exit 1; }
echo "  ok  hbbs 公鑰未變（用戶端 Key 不需更新）"
[ "$($SUDO sh -c 'cd "$1" && sha256sum ./*' _ "$RESTORED/data/recordings" | cut -d' ' -f1)" = "$RECORDING_SHA" ] \
  || { echo "錄影檔雜湊不一致" >&2; exit 1; }
echo "  ok  錄影檔雜湊一致"
[ "$($SUDO sha256sum "$RESTORED/data/managed-builds/drill-artifact.bin" | cut -d' ' -f1)" = "$ARTIFACT_SHA" ] \
  || { echo "建置產物雜湊不一致" >&2; exit 1; }
echo "  ok  建置產物雜湊一致"
[ "$($SUDO stat -c %a "$RESTORED/.env")" = 600 ] || { echo "還原後 .env 權限不是 600" >&2; exit 1; }
echo "  ok  還原後 .env 權限 600"

echo "演練通過：備份 → 銷毀 → 還原 → 資料與登入功能完整"
