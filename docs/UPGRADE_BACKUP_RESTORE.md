# 升級、備份、還原與遷移指南

本文件是本專案升級／備份／還原／遷移主機的權威指南，涵蓋 Docker Compose
（一般與受管模式）、GKE、Zeabur 三種部署。其他文件（README、
[GKE_DEPLOYMENT.md](GKE_DEPLOYMENT.md)、
[GKE_DOCKER_IMAGE_UPDATE.md](GKE_DOCKER_IMAGE_UPDATE.md)、
[managed-deployment.md](managed-deployment.md)）的備份段落以本文件為準。

Compose 的備份與還原已自動化為腳本，並由 CI 演練持續驗證
（`scripts/backup-restore-drill.sh`：起一套部署、灌入代表性資料、
備份 → 銷毀 → 還原 → 驗證登入與資料完整）。GKE／Zeabur 的程序為
手動指令，尚未在真實叢集／平台實機演練，見文末「驗證狀態」。

## 先懂三件事

1. **狀態在哪裡**：全部狀態只有四類——MySQL 資料庫、hbbs 金鑰
   （`id_ed25519`／`id_ed25519.pub`）、部署設定與密鑰（`.env`／K8s
   Secret／Zeabur 變數）、檔案型資料（錄影、用戶端建置產物、Caddy
   憑證）。web 與 api 映像本身無狀態。品牌 logo、策略、設定層都在
   MySQL 裡，不需另外備份檔案。
2. **金鑰遺失的代價不同**：
   - `id_ed25519` 遺失或更換：所有用戶端必須更新 Key 才能連線。
   - `SECRET_ENCRYPTION_KEY`（未設定時為 `JWT_SECRET`）遺失或更換：
     資料庫內加密儲存的 TOTP 密鑰與整合密鑰（SMTP／OIDC／LDAP／
     SAML 等）全部無法解密，只能逐一重新設定、請使用者重綁 TOTP
     （見 [KEY-ROTATION.md](KEY-ROTATION.md)）。
   - 因此備份必須把資料庫與上述密鑰**一起**保存，且備份檔本身
     等同全部密鑰與個資，必須加密存放（見「備份安全」）。
3. **schema 遷移是啟動時自動、加法式的**：api 啟動時自動建表、
   補欄位、補索引（`api/src/db.rs`），沒有獨立 migration 指令，
   也沒有 schema 版本表。遷移只新增表／欄位／索引與拓寬欄位，
   不刪除或改名。降版時舊版程式面對新 schema 通常可啟動，但
   資料層有單向點（見「回滾判斷」），所以升級前備份不可省略。

## 備份清單（每種部署對照）

| 項目 | Compose | GKE | Zeabur | 備註 |
|---|---|---|---|---|
| MySQL 資料 | `data/mysql/`（邏輯備份 mysqldump） | PVC `mysql-data`（mysqldump） | mysql 服務 volume `data` | 使用者、群組、設備、通訊錄、審計、設定、品牌、錄影紀錄表都在此 |
| hbbs 金鑰 | `data/hbbs/id_ed25519(.pub)` | PVC `rustdesk-data` 的 `/data/id_ed25519(.pub)`（受管同） | hbbs 服務 volume `data` 的 `/root/id_ed25519(.pub)` | 另含 hbbs SQLite；hbbr 與 hbbs 共用同一組金鑰 |
| 部署設定與密鑰 | `.env` + compose 檔 | Secret `rustdesk-secrets`（受管另 `rustdesk-managed-secrets`）+ ConfigMap `rustdesk-config` + `deploy/gke*` YAML | 各服務環境變數（JWT_SECRET、ADMIN_PASS 等） | 含 JWT_SECRET、SECRET_ENCRYPTION_KEY、MYSQL 密碼、SMTP/LDAP 密鑰、受管 RUSTDESK_CORE_TOKEN 等 |
| 錄影檔案 | `data/recordings/` | PVC `recordings-data` | api 服務 volume `recordings` | 必須與 MySQL 的 `session_recordings` 表同一時間點備份 |
| 用戶端建置產物 | `data/managed-builds/`（受管） | PVC `build-artifacts`（受管） | 不支援（無產物卷） | 產物有保存期限與配額，逾期自動清理 |
| Caddy 憑證與設定 | `data/caddy-data/`、`data/caddy-config/`、`deploy/compose/Caddyfile` | PVC `caddy-data` + ConfigMap `caddy-config` | 平台代管 TLS | 遺失可重新申請憑證，但備份可免除重新簽發與限流風險 |
| GeoIP 資料庫 | `data/geoip/` | PVC `geoip-data` | api 服務 volume `geoip` | **不需備份**，啟動時自動重新下載 |

後台「設定 → 設定備份」的 JSON 匯出只含設定層（settings、管理角色、
策略、控制角色、告警規則），不含使用者／設備／通訊錄，**不能取代**
上述完整備份；它適合升級前多留一份設定快照。

## 備份安全（必讀）

- 備份檔含 `.env` 全部密鑰、hbbs 私鑰、密碼雜湊、TOTP 密文與
  審計個資。**離開部署主機前必須加密**，例如
  [age](https://age-encryption.org/)：

  ```bash
  age -r <你的 age 公鑰> -o rustdesk-backup-YYYYMMDD-HHMMSS.tar.gz.age \
      rustdesk-backup-YYYYMMDD-HHMMSS.tar.gz
  # 解密：age -d -i <私鑰檔> -o rustdesk-backup-....tar.gz rustdesk-backup-....tar.gz.age
  ```

  或 `gpg --symmetric --cipher-algo AES256 <備份檔>`。
  加密金鑰／密碼須與備份分開保存（密碼管理器），否則備份等同遺失。
- **加密只保機密、不保真實性**：任何人都能用你的 age 公鑰加密偽造
  備份，`.sha256` 與 manifest 也未簽章、可整組替換。備份內含
  compose 檔、`.env` 與 SQL，還原等同執行備份作者指定的映像與
  資料庫內容——**只能還原自己產生且來源可驗證的備份**。請另以
  minisign／gpg 簽章備份檔，或把校驗值抄錄到密碼管理器，還原前
  比對；來源不明的備份一律不要還原。
- 本機備份檔權限保持 `600`（備份腳本已設定），目錄 `700`。
- 不要把備份檔提交進 git（`.gitignore` 已排除 `backups/` 與
  `rustdesk-backup-*.tar.gz*`）、不要放公開物件儲存、不要經未加密
  通道傳輸。
- 備份若曾離開受控環境或疑似外洩，視同全部密鑰外洩，還原後須
  輪換：JWT_SECRET、SECRET_ENCRYPTION_KEY（依
  [KEY-ROTATION.md](KEY-ROTATION.md)，注意密文遷移限制）、MySQL
  密碼、API token、RUSTDESK_CORE_TOKEN／BUILD_TOKEN／
  MANAGED_WS_SECRET；**強制全部使用者重設密碼並重綁 TOTP**
  （備份含密碼雜湊與 TOTP 密文，換加密金鑰救不回已外洩的舊密文）；
  逐一輪換 SMTP／OIDC／LDAP／SAML 等整合密鑰本身；hbbs 私鑰在
  備份內，外洩即須輪換金鑰並通知全部用戶端更新 Key。
- 定期實際還原演練（至少每季或每次大版升級前）：沒驗證過的備份
  不算備份。Compose 可直接跑 `scripts/backup-restore-drill.sh`
  （演練用一次性資料，不碰正式部署，但埠與 container_name 固定，
  請在無正式部署的機器上跑）。

## Docker Compose：備份

在部署目錄（`docker-compose.yml` 與 `.env` 所在目錄）執行。
錄影檔由 api（uid 65532）以權限 600 寫入、hbbs 私鑰為 root 擁有，
備份與還原請以 root 或 `sudo` 執行，否則會因讀不到檔案而中止
（不會產出缺檔的假成功備份）：

```bash
# 一般模式；STOP_API=1 先停 api／hbbs／hbbr 取得一致快照（升級前建議，備份期間連線中斷），備份後自動啟回
sudo STOP_API=1 scripts/backup-compose.sh       # 產出 ./backups/rustdesk-backup-<時間>.tar.gz
```

受管模式須帶上疊加的 compose 檔清單（與啟動時相同）：

```bash
sudo COMPOSE_FILES="docker-compose.yml docker-compose.build.yml docker-compose.managed.yml" \
  STOP_API=1 scripts/backup-compose.sh
```

腳本內容（與文件一致，CI 演練驗證；含 flock 防重疊、暫存檔原子
rename、特殊檔案攔截、dump 完成標記檢查）：

1. `mysqldump --single-transaction --routines --triggers --events`
   邏輯備份（密碼只在容器內由環境變數讀取，不進主機 argv／log）。
2. 複製 `.env`、compose 檔、`data/hbbs`、`data/recordings`、
   `data/managed-builds`、`data/caddy-data`、`data/caddy-config`、
   `deploy/compose/Caddyfile`（存在的才納入；GeoIP 不納入）。
3. 寫入 `metadata.txt`（時間、compose 檔、git HEAD、映像清單）與
   `MANIFEST.sha256` 逐檔校驗清單，打包為權限 `600` 的 tar.gz，
   並產生外層 `.sha256` 校驗檔。
4. 缺 `data/hbbs/id_ed25519` 時中止——缺金鑰的備份還原後用戶端
   全數要更新 Key，不應被誤認為完整備份。

不停 api 的備份（`STOP_API` 未設）適用日常備份：mysqldump 本身
一致，但備份期間新上傳的錄影可能只進了檔案或只進了資料庫；
還原後無主錄影檔 24 小時後自動清理、指向不存在檔案的紀錄播放
回 404 可手動刪除（見 [RECORDINGS.md](RECORDINGS.md)）。

排程範例（crontab，每日 03:30，備份後自行加密上傳異地）：

```cron
30 3 * * * cd /opt/remote-access-console && STOP_API=1 scripts/backup-compose.sh /var/backups/rustdesk >> /var/log/rustdesk-backup.log 2>&1  # log 檔權限請設 600
```

保留策略建議：每日 7 份、每週 4 份、每月 6 份，異地至少一份，
且刪除舊備份前先確認新備份可還原。

## Docker Compose：還原與遷移主機

還原與遷移是同一個流程：在目標目錄還原備份。遷移主機時先在舊機
備份、加密傳輸到新機，再於新機的全新目錄還原；確認新機正常後
才切換 DNS／用戶端設定，舊機保留到驗證完成。

```bash
mkdir -p /opt/remote-access-console && cd /opt/remote-access-console
# 取得與備份相同或更新版本的 repo（還原腳本與 compose 檔）
git clone https://github.com/es94111/remote-access-console.git .
git checkout <備份 metadata.txt 記錄的版本 tag 或 git_head>
# 解密備份（若有加密）後還原：
sudo scripts/restore-compose.sh /path/to/rustdesk-backup-YYYYMMDD-HHMMSS.tar.gz
```

受管模式還原同樣要帶 `COMPOSE_FILES`（與備份時相同），且受管
核心映像須先在新機建置（見 [managed-deployment.md](managed-deployment.md)）。

還原腳本行為：

1. 驗證外層 `.sha256`（缺校驗檔須明示 `RESTORE_ALLOW_UNVERIFIED=1`
   才放行）；拒絕含絕對路徑、`..`、連結／FIFO／裝置檔或白名單外
   路徑的 tar，避免備份把檔案寫出部署目錄（路徑防護不代表備份
   可信，見「備份安全」的信任邊界）。
2. 逐檔驗證 `MANIFEST.sha256` 且與解出檔案全集一致後才寫入；
   目標目錄已有部署（`.env` 或 `data/mysql` 非空）時拒絕覆寫，
   加 `--force` 才覆寫：先以舊設定 `docker compose down` 並快照
   現況 `.env`／compose 檔到 `pre-restore-backup-<時間>/`，再寫入。
   目標目錄含既有符號連結時一律拒絕。
3. 還原 `.env`（權限 `600`）、compose 檔與 `data/` 下檔案資料；
   以 root 執行時自動 `chown 65532:65532` 錄影／GeoIP／建置產物
   目錄（api 自 v0.21.0 以 uid 65532 執行），非 root 時印出需
   手動執行的指令。
4. 先只啟動 MySQL，重建 `.env` 指定的資料庫（確保是還原而非與
   既有表合併；遷移時可改庫名）後匯入 `mysql.sql`，再啟動全部
   服務並等待
   `GET http://127.0.0.1:21114/api/health` 通過。

注意：備份內的 compose 檔會覆寫目標目錄的同名檔案。若這是升級
失敗還原、想保留新版映像標籤，還原後手動把 `API_IMAGE`／
`WEB_IMAGE` 或 compose 預設標籤改回目標版本再 `docker compose up -d`。

### 還原後檢查（不可省略）

1. **管理員登入**：用還原當下的管理員帳密登入後台。`ADMIN_USER`／
   `ADMIN_PASS` 環境變數只在資料庫**沒有任何管理員**時種子建立，
   不會覆寫還原資料庫的密碼；但兩者仍須存在且合規（JWT_SECRET
   ≥32 字元、ADMIN_PASS ≥12 字元），否則 api 拒絕啟動。
2. **hbbs 公鑰未變**：`sha256sum data/hbbs/id_ed25519.pub` 與備份前
   一致，用戶端 Key 不需更新。
3. **資料筆數**：使用者、設備、通訊錄、錄影、審計筆數與備份前
   一致（後台各頁或 API 查詢）；錄影可播放。
4. **密鑰可用**：TOTP 登入、SMTP 測試信、OIDC／SAML／LDAP 連線
   正常；log 無「密鑰密文解密失敗」。失敗代表
   `SECRET_ENCRYPTION_KEY`／`JWT_SECRET` 與備份當下不同。
5. **權限範圍**：確認管理員名單與角色無異常新增（還原不應引入
   新帳號）；API token 清單與備份前一致，來源不明的 token 立即刪除。
6. **對外通道**：TLS 反代、WSS（`/ws/id`、`/ws/relay`）、hbbs／hbbr
   埠（21115–21117）與 DNS 指向正確；明文 WS 21118／21119 與
   web 8080、api 21114 不得直接對外。

## Docker Compose：升級

### 升級前檢查清單

- [ ] 讀目標版本的 GitHub Release notes，特別注意「升級注意」、
      單向變更（密鑰加密、token 格式、MySQL 版本）與最低跳版限制。
- [ ] 完整備份（`STOP_API=1 scripts/backup-compose.sh`）並加密
      異地保存；後台另下載一份設定 JSON 快照。
- [ ] 記錄目前版本：`curl -s http://127.0.0.1:21114/api/health`
      （回傳 `version`）、`docker compose images`。
- [ ] 確認磁碟空間足夠（備份 + 新映像 + MySQL 升級暫存）。
- [ ] 通知使用者維護窗口：升級期間 api／web 短暫中斷，既有遠端
      連線（hbbs／hbbr 不重啟時）不受影響；若同時升級 core 映像，
      連線會中斷。

### 版號跳躍原則

- 同 major 內可跨 minor 直接升級（例如 v0.18.0 → v0.22.0）：
  schema 遷移為冪等加法式，啟動時一次補齊。
- 跨越含單向資料變更的版本（Release notes 會標示，例如 v0.21.0
  密鑰加密）後，降版須走還原流程，不能只換映像（見回滾判斷）。
- MySQL 大版本（8.0 → 8.4）是原地單向升級、不可降回：8.0 已於
  2026 年 4 月 EOL，範本已改用 8.4 LTS；既有 8.0 資料卷被 8.4
  容器開啟後即完成升級，舊 8.0 映像將拒絕啟動。升級 MySQL 前
  務必先邏輯備份並下載備份檔。MySQL 修補版本（8.4.x 內）可直接
  換映像標籤。
- hbbs／hbbr（官方 `rustdesk/rustdesk-server`，目前 1.1.16）與
  api／web 版號獨立；升級 core 前看
  [API_COMPATIBILITY.md](API_COMPATIBILITY.md) 的相容矩陣。

### 升級步驟（一般模式）

```bash
cd /opt/remote-access-console
sudo STOP_API=1 scripts/backup-compose.sh   # 1. 備份（見上）
git pull                                     # 2. 更新 compose 檔與文件
# 3. 確認 docker-compose.yml 預設映像標籤為目標版本，
#    或在 .env 以 API_IMAGE / WEB_IMAGE 指定版本或 digest
docker compose pull api web                  # 4. 拉新映像
# v0.21.0 起 api 以 uid 65532 執行，舊部署首次升級前先修正擁有者：
sudo chown -R 65532:65532 ./data/geoip ./data/recordings
docker compose up -d                         # 5. 啟動（api 啟動時自動遷移 schema）
curl -s http://127.0.0.1:21114/api/health    # 6. 驗證 version 與 db 狀態
docker compose logs -f api                   #    確認無遷移/解密錯誤
```

受管模式：先依 [managed-deployment.md](managed-deployment.md) 重建
受管核心映像，再以相同的 `COMPOSE_FILES` 疊加啟動；另含
`./data/managed-builds` 的 chown。

### 升級後驗證

管理員與一般使用者登入、設備列表與通訊錄同步、建立一條測試連線
（直連與中繼）、錄影上傳／播放（若啟用）、審計有新紀錄、後台
版本顯示為目標版本。任一核心功能異常且無法快速修復時，依下節
判斷回滾。

### 回滾判斷

| 情境 | 做法 |
|---|---|
| 新版只是映像問題、schema 未被新版改動、無單向資料變更 | 把 `API_IMAGE`／`WEB_IMAGE`（或 compose 標籤）改回舊版，`docker compose up -d`。api 與 web 須同版回滾。 |
| 新版已遷移 schema 但僅加法式變更、未寫入單向資料 | 舊版通常可直接啟動；先在複本環境驗證再回滾正式環境，並密切看 log。 |
| 跨越單向變更（v0.21.0 密鑰加密、新格式 API token、MySQL 8.0→8.4 等）或資料已損壞 | **不要只換映像**。停服務，以升級前備份走還原流程（`--force`），映像標籤改回舊版後啟動。升級後產生的新資料將遺失，先評估影響並通知使用者。 |

## GKE：備份、還原、升級

命名空間 `rustdesk`；PVC：`mysql-data`、`rustdesk-data`（hbbs 金鑰
與 SQLite）、`geoip-data`、`recordings-data`、`caddy-data`，受管另
`build-artifacts`。Secret `rustdesk-secrets`（受管另
`rustdesk-managed-secrets`）、ConfigMap `rustdesk-config`。

### 備份

```bash
set -euo pipefail; umask 077
mkdir -p backups && chmod 700 backups
# MySQL 邏輯備份（密碼在 Pod 內由環境變數讀取）
kubectl -n rustdesk exec deployment/mysql -- sh -c \
  'MYSQL_PWD="$MYSQL_ROOT_PASSWORD" exec mysqldump -u root \
     --single-transaction --routines --triggers --events --hex-blob \
     --set-gtid-purged=OFF "$MYSQL_DATABASE"' \
  > "backups/rustdesk-mysql-$(date +%F-%H%M%S).sql"
# hbbs 金鑰與 SQLite（一般模式 core 為 s6 單 Pod，資料在 /data）
kubectl -n rustdesk exec deployment/rustdesk-core -c rustdesk-server -- \
  tar czf - -C /data . > "backups/rustdesk-core-$(date +%F-%H%M%S).tar.gz"
# 錄影：api 映像為 distroless（無 tar/sh），改以一次性 Pod 掛載 PVC 打包。
# 與 MySQL 同一時間點；嚴格一致性先 scale api 0 再備份、完成後 scale 回。
kubectl -n rustdesk run recordings-backup --rm -i --restart=Never \
  --image=busybox:1.37 --overrides='{"spec":{"containers":[{"name":"recordings-backup","image":"busybox:1.37","command":["tar","czf","-","-C","/data/recordings","."],"volumeMounts":[{"name":"recordings-data","mountPath":"/data/recordings","readOnly":true}]}],"volumes":[{"name":"recordings-data","persistentVolumeClaim":{"claimName":"recordings-data"}}]}}' \
  > "backups/rustdesk-recordings-$(date +%F-%H%M%S).tar.gz"
# 設定與密鑰（輸出含明文密鑰，檔案權限 600、加密保存）
kubectl -n rustdesk get secret rustdesk-secrets -o yaml > backups/rustdesk-secrets.yaml
kubectl -n rustdesk get configmap rustdesk-config -o yaml > backups/rustdesk-config.yaml
# 注意：上述 YAML 含 resourceVersion/uid 等 metadata 且值為 base64（非加密），
# 還原 apply 前須移除 metadata 的 resourceVersion/uid/creationTimestamp/managedFields。
chmod 600 backups/*
```

受管模式另備份建置產物 PVC `build-artifacts`（同錄影的一次性
Pod 方式）與 Secret
`rustdesk-managed-secrets`；core 金鑰在 hbbs 容器的 `/data`。
正式環境另建議啟用 Persistent Disk snapshot 排程或改用 Cloud SQL
自動備份，作為邏輯備份之外的第二層。

### 還原（全新叢集／命名空間）

1. 依 [GKE_DEPLOYMENT.md](GKE_DEPLOYMENT.md) 建命名空間、Secret、
   ConfigMap（用備份的 YAML 還原，值須與備份當下一致，特別是
   `JWT_SECRET`／`SECRET_ENCRYPTION_KEY`／MySQL 密碼），apply
   `deploy/gke/`（受管另疊加 `deploy/gke-managed/`），但先把 api
   scale 0，避免空庫被種子管理員與遷移搶先寫入：

   ```bash
   kubectl -n rustdesk scale deployment/api --replicas=0
   kubectl -n rustdesk rollout status deployment/mysql
   ```

2. 匯入 MySQL：

   ```bash
   kubectl -n rustdesk exec -i deployment/mysql -- sh -c \
     'MYSQL_PWD="$MYSQL_ROOT_PASSWORD" exec mysql -u root "$MYSQL_DATABASE"' \
     < backups/rustdesk-mysql-<時間>.sql
   ```

3. 還原 hbbs 金鑰與錄影：在對應工作負載 scale 0 時，以一次性
   Pod 掛載 PVC 寫入（避免運行中覆寫金鑰／SQLite 的競態；api
   映像為 distroless，無 tar/sh 可 exec）：

   ```bash
   kubectl -n rustdesk scale deployment/rustdesk-core --replicas=0
   kubectl -n rustdesk run core-restore --rm -i --restart=Never \
     --image=busybox:1.37 --overrides='{"spec":{"containers":[{"name":"core-restore","image":"busybox:1.37","command":["tar","xzf","-","-C","/data"],"stdin":true,"volumeMounts":[{"name":"rustdesk-data","mountPath":"/data"}]}],"volumes":[{"name":"rustdesk-data","persistentVolumeClaim":{"claimName":"rustdesk-data"}}]}}' \
     < backups/rustdesk-core-<時間>.tar.gz
   kubectl -n rustdesk scale deployment/rustdesk-core --replicas=1
   kubectl -n rustdesk rollout status deployment/rustdesk-core
   ```

   錄影同理：api 維持 scale 0，以一次性 Pod 掛載 `recordings-data`
   PVC 解壓到 `/data/recordings`，並在該 Pod 內
   `chown -R 65532:65532 /data/recordings`（api 以 uid 65532 執行；
   範本已設 fsGroup 65532，仍建議確認擁有者）。受管建置產物
   PVC `build-artifacts` 亦同。
4. api scale 回 1，驗證 `/api/health`、管理員登入、hbbs 公鑰
   （`kubectl -n rustdesk exec deployment/rustdesk-core -c rustdesk-server -- cat /data/id_ed25519.pub`）
   與備份前一致，並完成「還原後檢查」清單。

### 升級與回滾

依 [GKE_DOCKER_IMAGE_UPDATE.md](GKE_DOCKER_IMAGE_UPDATE.md)：先備份，
以 digest 釘版更新 `deploy/gke/workloads.yaml` 的 api／web 映像
（文字版號與 digest 必須同步，不可只改其一），`kubectl apply` 後
`kubectl rollout status`。回滾判斷同 Compose：僅映像問題可用
`kubectl rollout undo deployment/api`（web 同步）；跨單向變更或
schema 已被新版改動時，rollout undo 不足，須以備份還原資料庫。

## Zeabur：備份、還原、升級

Zeabur 為託管平台，volume 無主機路徑，備份以服務 shell 匯出：

1. **MySQL**：在 mysql 服務 shell 執行
   `MYSQL_PWD="$MYSQL_ROOT_PASSWORD" mysqldump -u root --single-transaction --routines --triggers --events --hex-blob --set-gtid-purged=OFF "$MYSQL_DATABASE" > /tmp/backup.sql`，
   再下載該檔（或直接以平台提供的資料庫備份功能）；下載後
   `chmod 600`，並刪除服務內的明文 `/tmp/backup.sql`。
2. **hbbs 金鑰**：在 hbbs 服務 shell 下載 `/root/id_ed25519` 與
   `/root/id_ed25519.pub`（權限 600、加密保存）；公鑰同時是模板
   變數 `HBBS_PUBLIC_KEY` 的值，記錄下來。
3. **錄影**：api 服務 volume `recordings`（`/data/recordings`）
   打包下載；與 MySQL 同一時間點。注意：舊範本部署的 api 沒有
   recordings 卷，錄影寫在容器層、redeploy 即遺失——先在 Zeabur
   為 api 服務新增 volume 掛載 `/data/recordings` 並設定
   `RUSTDESK_RECORDING_DIR=/data/recordings`，再啟用錄影功能。
4. **設定與密鑰**：記錄各服務環境變數，特別是 api 的
   `JWT_SECRET`、`SECRET_ENCRYPTION_KEY`（選填）、`ADMIN_PASS`，
   與 mysql 的密碼；這些值在 Zeabur 服務變數頁查看，備份時抄錄
   到密碼管理器，不要只存在 Zeabur 專案內。

還原／遷移：以模板重新部署（或新專案），在 mysql 服務匯入
`backup.sql`、把金鑰放回 hbbs volume `/root`、錄影放回 api
volume，並把環境變數設回備份當下值（特別是 JWT／加密金鑰與
`HBBS_PUBLIC_KEY`），redeploy 後完成「還原後檢查」。升級：先備份，
把 api／web 服務映像標籤改為目標版本後 redeploy；MySQL 8.0→8.4
單向警告同 Compose。回滾判斷同 Compose 一節。

## 授權與版本對應（對標官方 Pro 的授權遷移）

本專案不使用官方 Server Pro 授權，無授權檔需遷移；遷移主機只需
帶走上述四類狀態。版本對應：api 與 web 必須同版；hbbs／hbbr
1.1.16 與用戶端相容性見 [API_COMPATIBILITY.md](API_COMPATIBILITY.md)；
MySQL 8.4 LTS。從官方 Pro 或 OSS 遷入本專案時，帳號／通訊錄
資料格式不相容，須以 CSV／後台匯入重建，不在本文件範圍。

## 驗證狀態

- **已自動化演練（CI 每次 PR 與 main push）**：Compose 一般模式
  完整備份 → 銷毀 → 還原，驗證使用者／群組／設備／共享通訊錄／
  品牌／錄影（紀錄與檔案雜湊）／建置產物雜湊／審計／管理員與
  一般使用者登入／hbbs 公鑰不變／備份與 `.env` 權限 600。
  腳本：`scripts/backup-restore-drill.sh`。
- **未實機驗證**：GKE PVC 還原、Zeabur 匯出／匯入、受管模式
  （managed compose）備份還原、MySQL 8.0→8.4 實際升級、Caddy
  憑證還原。這些程序依部署檔與平台慣例撰寫，首次執行請在隔離
  環境演練後再用於正式環境。
