# GKE Docker Image 更新與回復手冊

> 升級／備份／還原的權威程序見 [UPGRADE_BACKUP_RESTORE.md](UPGRADE_BACKUP_RESTORE.md)；本文件保留 GKE 專屬步驟，兩者不一致時以權威指南為準。

本手冊適用於目前的 RustDesk GKE 部署：

| 項目 | 值 |
|---|---|
| Google Cloud 專案 | `your-project` |
| GKE 叢集 | `rustdesk` |
| 區域 | `asia-east1` |
| Namespace | `rustdesk` |
| 對外網域 | `desk.example.com` |
| 共用固定 IP | `203.0.113.10` |

> 以下指令以 **Google Cloud Shell** 為例。GKE 不使用 Watchtower 或 `docker compose pull` 更新；應透過 Kubernetes Deployment 進行滾動更新。

## 1. 更新原則

- 更新 Deployment 不會改變 `desk.example.com`、固定 IP 或 LoadBalancer Service。
- MySQL、RustDesk 金鑰、GeoIP 資料庫及 Caddy 憑證都有 PersistentVolumeClaim；正常更新 Pod 不會刪除資料。
- 一次只更新一項服務，確認健康後再更新下一項。
- 正式環境應使用不可變的版本標籤或 image digest，不建議長期使用 `latest`。
- `kubectl set image` 只修改叢集內的 Deployment；成功後也要同步修改 Git 內的 YAML，否則下次 `kubectl apply` 可能還原成舊版本。

## 2. 連線到叢集

```bash
gcloud container clusters get-credentials rustdesk \
  --region=asia-east1 \
  --project=your-project

kubectl config current-context
kubectl -n rustdesk get deployments
```

查看目前使用的 Image：

```bash
kubectl -n rustdesk get deployments \
  -o custom-columns='DEPLOYMENT:.metadata.name,IMAGE:.spec.template.spec.containers[*].image,READY:.status.readyReplicas'
```

建議先保存更新前的 Deployment 歷史：

```bash
kubectl -n rustdesk rollout history deployment/api
kubectl -n rustdesk rollout history deployment/web
kubectl -n rustdesk rollout history deployment/rustdesk-core
kubectl -n rustdesk rollout history deployment/rustdesk-admin-edge
```

## 3. 更新前備份

建立備份目錄：

```bash
mkdir -p backups
```

### 備份 MySQL

```bash
kubectl -n rustdesk exec deployment/mysql -- sh -c \
  'exec mysqldump -u root --password="$MYSQL_ROOT_PASSWORD" --single-transaction --routines --triggers rustdesk' \
  > "backups/rustdesk-mysql-$(date +%F-%H%M%S).sql"
```

### 備份 RustDesk 金鑰與 SQLite 資料

```bash
kubectl -n rustdesk exec deployment/rustdesk-core -c rustdesk-server -- \
  tar czf - -C /data . \
  > "backups/rustdesk-core-$(date +%F-%H%M%S).tar.gz"

ls -lh backups/
```

請把備份另外下載或存入安全的雲端儲存空間，不要只留在 Cloud Shell。

## 4. API／Web Image 更新

目前部署檔以已驗證的 image digest 鎖定 API 與 Web 版本（目前為 `v0.14.1`）。更新時請先找出目標 tag 對應的 digest，再更新 `deploy/gke/workloads.yaml`，避免 `latest` 在重新建立 Pod 時不知不覺換版。

先更新 API（以下為目前 `v0.14.1` 的已驗證 digest；升級時替換成目標版本的 digest）：

```bash
kubectl -n rustdesk set image deployment/api \
  api="es94111/rustdesk-api@sha256:eba98144194eaa1a68c83e8af1173ebd25b39d49fc64a724148d6d253f28f6bb"
kubectl -n rustdesk rollout status deployment/api --timeout=10m

curl --fail --show-error \
  https://desk.example.com/api/login-options
```

API 驗證成功後再更新 Web：

```bash
kubectl -n rustdesk set image deployment/web \
  web="es94111/rustdesk-web@sha256:3d77b7407cbc9d1dd1907d62d37ed7254c0e0c8ed8ef27ccb34e0752fd393f5e"
kubectl -n rustdesk rollout status deployment/web --timeout=10m

curl --fail --show-error --head \
  https://desk.example.com/
```

GeoIP 資料庫儲存在 API 專用的 `geoip-data` PVC。首次下載完成後，在更新前後各執行一次下列指令；checksum 相同代表沒有重新下載：

```bash
kubectl -n rustdesk exec deployment/api -- \
  sha256sum /data/geoip/GeoLite2-Country.mmdb
```

API 使用 `Recreate` 策略，避免兩個 Pod 同時掛載 ReadWriteOnce 的 GeoIP 磁碟，因此更新 API 時會有短暫服務中斷。

確認新 Pod 實際使用的 Image digest：

```bash
kubectl -n rustdesk get pods -l app=api \
  -o jsonpath='{.items[0].status.containerStatuses[0].imageID}'; echo

kubectl -n rustdesk get pods -l app=web \
  -o jsonpath='{.items[0].status.containerStatuses[0].imageID}'; echo
```

## 5. 建議做法：使用明確版本標籤

發布 Image 時使用唯一標籤，例如：

```text
es94111/rustdesk-api:2026.08.07-1
es94111/rustdesk-web:2026.08.07-1
```

套用新版本：

```bash
export API_TAG="2026.08.07-1"
export WEB_TAG="2026.08.07-1"

kubectl -n rustdesk set image deployment/api \
  api="es94111/rustdesk-api:${API_TAG}"
kubectl -n rustdesk rollout status deployment/api --timeout=10m

kubectl -n rustdesk set image deployment/web \
  web="es94111/rustdesk-web:${WEB_TAG}"
kubectl -n rustdesk rollout status deployment/web --timeout=10m
```

驗證成功後，同步修改 `deploy/gke/workloads.yaml` 內 API 與 Web 的 `image:`，再提交到版本控制。

## 6. 更新 RustDesk Server

先查明要部署的官方版本，不要直接猜測版本號。設定版本後更新：

```bash
export RUSTDESK_TAG="1.x.y"

kubectl -n rustdesk set image deployment/rustdesk-core \
  rustdesk-server="rustdesk/rustdesk-server-s6:${RUSTDESK_TAG}"

kubectl -n rustdesk rollout status \
  deployment/rustdesk-core --timeout=10m
```

檢查 hbbs、hbbr、Key 與 Relay 設定：

```bash
kubectl -n rustdesk logs deployment/rustdesk-core \
  -c rustdesk-server --tail=200

kubectl -n rustdesk exec deployment/rustdesk-core \
  -c rustdesk-server -- cat /data/id_ed25519.pub
```

日誌應顯示服務監聽 `21115-21119`，Relay 應為 `desk.example.com:21117`。因為此 Deployment 使用 `Recreate` 與同一顆資料磁碟，更新時會短暫中斷，但既有 Key 應保持不變。

驗證成功後，同步修改 `deploy/gke/workloads.yaml` 的 RustDesk Image tag。

## 7. 更新 Caddy

Caddy 負責 `desk.example.com` 的 HTTPS。使用明確的 Alpine Image tag：

```bash
export CADDY_TAG="2.x.y-alpine"

kubectl -n rustdesk set image deployment/rustdesk-admin-edge \
  caddy="caddy:${CADDY_TAG}"

kubectl -n rustdesk rollout status \
  deployment/rustdesk-admin-edge --timeout=10m

curl --fail --show-error --head \
  https://desk.example.com/
```

驗證成功後，同步修改 `deploy/gke/admin-edge.yaml.example` 的 Caddy Image tag。

## 8. 更新 MySQL

MySQL 更新風險高於無狀態服務。執行前必須確認：

1. 已完成並下載 MySQL 備份。
2. 已閱讀目標版本的升級與相容性說明。
3. 先做 `8.4.x` 的修補版本更新，不要直接跨到另一個主要版本。MySQL 8.0 已於 2026 年 4 月 EOL（8.0.46 為最後一版），範本已改用 8.4 LTS；既有 8.0 資料卷升到 8.4 是原地單向升級、不可降回 8.0，升級前務必先備份並下載備份檔。
4. 已安排維護時間，因為 MySQL 是單副本。

確定版本後才執行：

```bash
export MYSQL_TAG="8.4.13.1"

kubectl -n rustdesk set image deployment/mysql \
  mysql="mysql:${MYSQL_TAG}"

kubectl -n rustdesk rollout status \
  deployment/mysql --timeout=15m

kubectl -n rustdesk logs deployment/mysql --tail=200
```

接著重新驗證 API。MySQL 如果已升級資料格式或 schema，單純 `rollout undo` 不一定能安全降版，必要時應從備份還原。

## 9. 完整驗證

```bash
kubectl -n rustdesk get deployments
kubectl -n rustdesk get pods
kubectl -n rustdesk get pvc
kubectl -n rustdesk get services

curl --fail --show-error --head \
  https://desk.example.com/

curl --fail --show-error \
  https://desk.example.com/api/login-options
```

預期結果：

- 五個 Deployment 均為 Ready。
- 四個 PVC（含 GeoIP）均為 `Bound`。
- 四個 LoadBalancer Service 仍共用 `203.0.113.10`。
- `desk.example.com` 的 HTTPS 憑證有效。
- API 與管理後台正常回應。
- RustDesk 用戶端可註冊、直連或透過 Relay 連線。

## 10. 更新失敗時排錯

先找出失敗的 Pod：

```bash
kubectl -n rustdesk get pods
kubectl -n rustdesk describe pod POD_NAME
kubectl -n rustdesk logs POD_NAME --all-containers --tail=200
kubectl -n rustdesk logs POD_NAME --all-containers --previous --tail=200
```

常見原因：

- Image tag 不存在或 Registry 無法拉取。
- 新版需要不同的環境變數。
- API 與資料庫 schema 不相容。
- 新版 RustDesk Server 使用不同設定或啟動參數。
- CPU／記憶體需求超過目前設定。

## 11. 回復上一版

查看歷史：

```bash
kubectl -n rustdesk rollout history deployment/DEPLOYMENT_NAME
```

回復上一個 Deployment revision：

```bash
kubectl -n rustdesk rollout undo deployment/DEPLOYMENT_NAME
kubectl -n rustdesk rollout status \
  deployment/DEPLOYMENT_NAME --timeout=10m
```

例如：

```bash
kubectl -n rustdesk rollout undo deployment/api
kubectl -n rustdesk rollout undo deployment/web
kubectl -n rustdesk rollout undo deployment/rustdesk-core
kubectl -n rustdesk rollout undo deployment/rustdesk-admin-edge
```

> 若前後兩版都使用 `latest`，回復的 ReplicaSet 仍可能重新拉到同一個最新版，因此無法保證真正回到舊 Image。這也是正式部署應使用唯一 tag 或 digest 的主要原因。

## 12. 建議更新順序

1. 建立並下載備份。
2. 記錄更新前 Image tag 與 digest。
3. 更新 API，等待 Ready 並測試 API。
4. 更新 Web，等待 Ready 並測試管理後台。
5. 有需要時再更新 RustDesk core。
6. Caddy 與 MySQL 分開安排更新。
7. 測試 RustDesk 用戶端直連與 Relay。
8. 將已驗證的 Image tag 同步回 Kubernetes YAML。
9. 提交版本控制並記錄更新日期。

完整部署、備份與網路架構請參考 [GKE 部署教學](GKE_DEPLOYMENT.md)。
