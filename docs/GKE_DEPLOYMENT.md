# Google Kubernetes Engine（GKE）部署教學

> 升級／備份／還原的權威程序見 [UPGRADE_BACKUP_RESTORE.md](UPGRADE_BACKUP_RESTORE.md)；本文件保留 GKE 專屬步驟，兩者不一致時以權威指南為準。

本教學會把此專案的 RustDesk Server 部署到 **GKE Autopilot**，適合個人或小型團隊先建立可用環境。完成後會得到：

- 一個固定公網 IP，同時提供 RustDesk ID、打洞、Relay 與 HTTPS 管理後台。
- 一個網域，讓 RustDesk 用戶端與管理後台共用相同主機名稱。
- 持久化的 RustDesk 金鑰／SQLite 資料與 MySQL 資料。
- 可用 `kubectl` 查看狀態、更新、備份及排錯的部署方式。

> 最後核對日期：2026-08-07。GKE 功能與價格會調整，部署前請再查看 [GKE 官方定價](https://cloud.google.com/kubernetes-engine/pricing?hl=zh-tw)。

## 1. 架構與限制

```mermaid
flowchart LR
    Client["RustDesk 用戶端"] -->|"TCP 21115/21116/21118\nUDP 21116"| PublicIP["Regional 固定 IP\n同一個網域"]
    Client -->|"TCP 21117/21119"| PublicIP
    Browser["瀏覽器 / RustDesk API"] -->|"HTTPS 443"| PublicIP

    PublicIP --> HBBS["hbbs"]
    PublicIP --> HBBR["hbbr"]
    PublicIP --> Caddy["Caddy HTTPS Edge"]
    Caddy --> Web["Web / nginx"]
    Web --> API["Rust API :21114"]
    API --> MySQL["MySQL 8"]

    HBBS --- CoreDisk["Persistent Disk\n金鑰與 SQLite"]
    HBBR --- CoreDisk
    MySQL --- DBData["Persistent Disk\nMySQL 資料"]
```

設計重點：

- `hbbs` 與 `hbbr` 由官方 s6 all-in-one 映像在同一個 Pod 內管理，並共用同一顆磁碟，避免兩者使用不同的 Ed25519 金鑰。
- 四個 L4 `LoadBalancer` Service 共用同一個 regional static IP；TCP/UDP 與連接埠組合彼此不重疊。
- `externalTrafficPolicy: Local` 用來保留來源 IP，這對 RustDesk 的 NAT 判斷與打洞較合適。
- Caddy 在同一個 IP 的 `80/443` 終止 TLS、自動續期憑證，再轉送給內部 Web；API 的 `21114` 與 MySQL 不直接暴露。
- MySQL 與 RustDesk core 都是單副本、使用 zonal `ReadWriteOnce` Persistent Disk。這是可持久化的小型部署，**不是跨區高可用架構**。

GKE 的 `LoadBalancer` Service 會建立 L4 passthrough Network Load Balancer；官方也允許多個 Service 在 protocol／port 不重疊時共用固定 IP。詳見 [LoadBalancer Service 參數](https://cloud.google.com/kubernetes-engine/docs/concepts/service-load-balancer-parameters)。

## 2. 事前準備

需要：

1. 已啟用帳單的 Google Cloud 專案。
2. 可管理 DNS A 記錄的網域，例如 `desk.example.com`。RustDesk ID、Relay、管理後台與 API 都使用此名稱。
3. 使用 Google Cloud Shell。Cloud Shell 已包含 `gcloud`、`kubectl`、`openssl` 與常用工具。
4. 本專案原始碼：

```bash
git clone https://github.com/es94111/remote-access-console.git
cd remote-access-console
```

本教學的 L4 設定使用 `networking.gke.io/l4-regional-external`，需要 GKE `1.33.1-gke.1779000` 以上。新建 Autopilot 叢集通常已符合；既有叢集請先確認版本。

## 3. 設定部署變數

在 Cloud Shell 設定以下變數。請把範例值換成自己的專案與網域：

```bash
export PROJECT_ID="your-google-cloud-project-id"
export REGION="asia-east1"
export CLUSTER_NAME="rustdesk-gke"
export PUBLIC_DOMAIN="desk.example.com"

gcloud config set project "$PROJECT_ID"
gcloud config set compute/region "$REGION"
```

`asia-east1` 是台灣區域。若主要使用者不在台灣，請選離使用者較近的區域；Relay 流量的延遲與網路輸出費用通常比控制面的所在地更重要。

## 4. 啟用 API 並建立 Autopilot 叢集

```bash
gcloud services enable \
  container.googleapis.com \
  compute.googleapis.com

gcloud container clusters create-auto "$CLUSTER_NAME" \
  --location="$REGION" \
  --release-channel=regular

gcloud container clusters get-credentials "$CLUSTER_NAME" \
  --location="$REGION" \
  --project="$PROJECT_ID"
```

確認連線與版本：

```bash
kubectl cluster-info

gcloud container clusters describe "$CLUSTER_NAME" \
  --location="$REGION" \
  --format='value(currentMasterVersion)'
```

Autopilot 會代管節點、擴縮與安全基線，這也是 Google 建議的精簡 GKE 使用方式。可參考 [建立 Autopilot 叢集](https://cloud.google.com/kubernetes-engine/docs/how-to/creating-an-autopilot-cluster) 與 [Autopilot 概覽](https://cloud.google.com/kubernetes-engine/docs/concepts/autopilot-overview)。

## 5. 保留一個固定 IP

RustDesk TCP／UDP 與管理後台 HTTPS 都透過 L4 Service，因此只需一個 **regional** IP。

```bash
gcloud compute addresses create rustdesk-server-ip \
  --region="$REGION" \
  --network-tier=PREMIUM

export RUSTDESK_IP="$(gcloud compute addresses describe rustdesk-server-ip \
  --region="$REGION" --format='value(address)')"

printf 'Shared public IP: %s\n' "$RUSTDESK_IP"
```

## 6. 設定 DNS

到 DNS 服務商建立：

| 類型 | 名稱 | 值 | 建議 TTL |
|---|---|---|---|
| A | `desk.example.com` | `$RUSTDESK_IP` 顯示的 IP | 300 |

把表格中的名稱換成 `$PUBLIC_DOMAIN` 的實際值。若使用 Cloudflare，請先設成 **DNS only**，避免 ACME 驗證被 Proxy 攔截。確認解析結果：

```bash
dig +short "$PUBLIC_DOMAIN"
```

DNS 尚未生效時可以先繼續部署 Workload，但 Caddy 要等網域解析到固定 IP 後才能簽發 HTTPS 憑證。

## 7. 建立 Namespace、密碼與一般設定

先建立專用 Namespace：

```bash
kubectl apply -f deploy/gke/namespace.yaml
```

產生隨機密碼並建立 Kubernetes Secret。這些值只存入叢集，不會寫入 Git：

```bash
MYSQL_ROOT_PASSWORD="$(openssl rand -hex 24)"
MYSQL_PASSWORD="$(openssl rand -hex 24)"
JWT_SECRET="$(openssl rand -hex 32)"
ADMIN_PASS="$(openssl rand -base64 24 | tr -d '\n' | tr '/+' '_-')"

kubectl -n rustdesk create secret generic rustdesk-secrets \
  --from-literal=MYSQL_ROOT_PASSWORD="$MYSQL_ROOT_PASSWORD" \
  --from-literal=MYSQL_PASSWORD="$MYSQL_PASSWORD" \
  --from-literal=DATABASE_URL="mysql://rustdesk:${MYSQL_PASSWORD}@mysql:3306/rustdesk" \
  --from-literal=JWT_SECRET="$JWT_SECRET" \
  --from-literal=ADMIN_PASS="$ADMIN_PASS" \
  --dry-run=client -o yaml | kubectl apply -f -

kubectl -n rustdesk create configmap rustdesk-config \
  --from-literal=MYSQL_DATABASE=rustdesk \
  --from-literal=MYSQL_USER=rustdesk \
  --from-literal=ADMIN_USER=admin \
  --from-literal=RELAY_SERVER="${PUBLIC_DOMAIN}:21117" \
  --from-literal=CORS_ORIGIN="https://${PUBLIC_DOMAIN}" \
  --from-literal=OIDC_REDIRECT_URI="https://${PUBLIC_DOMAIN}/api/oauth/callback" \
  --from-literal=TZ=Asia/Taipei \
  --dry-run=client -o yaml | kubectl apply -f -

# 初始密碼請直接寫入密碼管理器，不要印到終端機、不要寫進 shell history，
# 也不要貼到任何聊天記錄或文件（review2-D D-L4）。
```

如需以環境變數提供 LDAP fallback，可另外把 `LDAP_URL`、`LDAP_BIND_DN`、`LDAP_USER_BASE`、`LDAP_USER_FILTER`、`LDAP_DISPLAY_NAME_ATTR` 加入 `rustdesk-config`，並將 `LDAP_BIND_PASSWORD` 加入 `rustdesk-secrets`；若改由管理後台設定則可省略。

若日後忘記管理員初始密碼，請直接在密碼管理器查閱；不要把 Secret 內容
base64 解碼印到終端機（review2-D D-L4）。若密碼管理器也遺失，請由已有
管理員帳號在後台重設，或重建 Secret 後重新部署（見上方第 7 節說明：
ADMIN_PASS 只用於首次種子資料）。

> `ADMIN_PASS` 只用於資料庫尚未建立管理員時的首次種子資料。若已在後台改過密碼，修改 Secret 不會覆寫資料庫內現有管理員密碼。

## 8. 部署資料庫與應用程式

```bash
kubectl apply -f deploy/gke/workloads.yaml

kubectl -n rustdesk rollout status deployment/mysql --timeout=10m
kubectl -n rustdesk rollout status deployment/api --timeout=10m
kubectl -n rustdesk rollout status deployment/web --timeout=10m
kubectl -n rustdesk rollout status deployment/rustdesk-core --timeout=10m
```

確認 Pod 與磁碟：

```bash
kubectl -n rustdesk get pods
kubectl -n rustdesk get pvc
```

預期四個 Deployment 都是 `AVAILABLE 1`，四個工作負載 PVC（`mysql-data`、`rustdesk-data`、`geoip-data`、`recordings-data`）都是 `Bound`。`standard-rwo` 在 Autopilot 會使用 Compute Engine balanced Persistent Disk，相關行為可參考 [GKE Persistent Volume](https://cloud.google.com/kubernetes-engine/docs/concepts/persistent-volumes)。

`recordings-data` 掛載到 API 的 `/data/recordings`（review3-D R3-N2）：API 以 `readOnlyRootFilesystem` 執行，未掛此 PVC 時啟用錄影會直接失敗；錄影檔案保存在此 PVC，重啟不遺失。

`geoip-data` 只掛載到 API 的 `/data/geoip`。首次啟動完成下載後，更新 API 時會直接重載既有 GeoIP 資料庫；更新 Web 不會碰觸這顆磁碟。API 只有在資料不存在或超過一週時才會下載更新。請勿把它改掛到 `rustdesk-data`，避免兩個 ReadWriteOnce 工作負載競爭同一顆磁碟。

自動下載的是國別資料庫。在受管覆疊使用城市定位時，將自行取得的 City 資料庫放入同一個 PVC，並在 `rustdesk-config` 設定 `RUSTDESK_GEOIP_CITY_DB` 為對應的容器內路徑。

## 9. 對外開放 RustDesk TCP/UDP

```bash
kubectl apply -f deploy/gke/networking.yaml
```

GKE 建立 L4 Load Balancer 通常需要數分鐘。持續查看：

```bash
kubectl -n rustdesk get service \
  rustdesk-hbbs-tcp rustdesk-hbbs-udp rustdesk-hbbr-tcp --watch
```

三個 Service 的 `EXTERNAL-IP` 都應等於 `$RUSTDESK_IP`。看到 IP 後按 `Ctrl+C`，再檢查完整狀態：

```bash
kubectl -n rustdesk get service \
  rustdesk-hbbs-tcp rustdesk-hbbs-udp rustdesk-hbbr-tcp
```

開放的連接埠如下：

| Service | Protocol | Port | 用途 |
|---|---|---:|---|
| hbbs | TCP | 21115 | NAT 類型測試 |
| hbbs | TCP + UDP | 21116 | 註冊、心跳、打洞與連線 |
| hbbs | TCP | 21118 | WebSocket ID 服務 |
| hbbr | TCP | 21117 | Relay |
| hbbr | TCP | 21119 | WebSocket Relay |

這些連接埠與 RustDesk 官方說明一致，詳見 [RustDesk Server Docker 文件](https://rustdesk.com/docs/en/self-host/rustdesk-server-oss/docker/)。

## 10. 在同一個 IP 建立管理後台 HTTPS

Caddy 會在現有 regional static IP 的 `80/443` 提供 HTTPS，自動向公開 CA 申請並續期憑證：

```bash
cp deploy/gke/admin-edge.yaml.example /tmp/rustdesk-admin-edge.yaml
sed -i "s/REPLACE_WITH_PUBLIC_DOMAIN/${PUBLIC_DOMAIN}/g" \
  /tmp/rustdesk-admin-edge.yaml

kubectl apply -f /tmp/rustdesk-admin-edge.yaml
```

等待 Caddy 與第四個 LoadBalancer Service 就緒：

```bash
kubectl -n rustdesk rollout status deployment/rustdesk-admin-edge --timeout=10m
kubectl -n rustdesk get service rustdesk-admin-edge --watch
```

`rustdesk-admin-edge` 的 `EXTERNAL-IP` 必須等於 `$RUSTDESK_IP`。DNS 必須直接解析到此 IP；若使用 Cloudflare，請持續保持 **DNS only**，因為 Cloudflare 一般 Proxy 不會轉送 RustDesk 的 `21115-21119` 原始 TCP／UDP 流量。

查看憑證簽發進度並驗證：

```bash
kubectl -n rustdesk logs deployment/rustdesk-admin-edge --tail=200

curl --fail --show-error --head "https://${PUBLIC_DOMAIN}/"
curl --fail --show-error "https://${PUBLIC_DOMAIN}/api/login-options"
```

瀏覽器開啟 `https://desk.example.com`（換成實際 `$PUBLIC_DOMAIN`）即可登入管理後台。

## 11. 設定 RustDesk 用戶端

取得 hbbs 公鑰：

```bash
kubectl -n rustdesk exec deployment/rustdesk-core -c rustdesk-server -- \
  cat /data/id_ed25519.pub
```

在所有 RustDesk 用戶端開啟「設定 → 網路」，填入：

| 欄位 | 值 |
|---|---|
| ID 伺服器 | `$PUBLIC_DOMAIN`，例如 `desk.example.com` |
| Relay 伺服器 | 可留空；若要明確指定，填 `$PUBLIC_DOMAIN:21117` |
| API 伺服器 | `https://$PUBLIC_DOMAIN` |
| Key | 上一個指令顯示的 `id_ed25519.pub` 內容 |

ID、Relay、API 與管理後台使用同一個網域和固定 IP；不同協定由連接埠分流。

## 12. 驗收清單

依序確認：

```bash
kubectl -n rustdesk get deployment
kubectl -n rustdesk get pods,pvc
kubectl -n rustdesk get service
```

- 五個 Deployment 均為 `READY 1/1`。
- 四個 PVC（含 Caddy 與 GeoIP）均為 `Bound`。
- 四個 L4 Service 共用 `$RUSTDESK_IP`。
- 後台能透過 HTTPS 登入。
- 兩台 RustDesk 用戶端都顯示已連線到自架伺服器。
- 測試一次直接連線；若打洞失敗，再確認 Relay 連線能成立。

## 13. 成本怎麼看

此部署會產生下列費用：

| 項目 | 本教學配置 | 計價重點 |
|---|---|---|
| GKE 叢集管理費 | 1 個 Autopilot 叢集 | 官方目前列示 US$0.10／叢集小時；每個帳單帳戶每月有 US$74.40 GKE free tier credit，可抵一個 Autopilot 或 zonal Standard 叢集的管理費。 |
| Autopilot 運算 | 約 1.75 vCPU、2.75 GiB 記憶體的 requests | 依區域、Autopilot 計價模式與實際執行時間收費；免費叢集管理額度不會抵掉 Pod 運算費。 |
| Persistent Disk | 10 GiB MySQL + 1 GiB RustDesk + 1 GiB GeoIP + 1 GiB Caddy | 依配置容量持續計費，不是只算已使用空間。 |
| L4 Load Balancer | 4 組 forwarding rules，共用 1 個 regional IP | 有 forwarding rule、資料處理與外部 IPv4 等費用。 |
| 網路輸出 | 直接連線失敗時的 Relay 流量 | 通常是最需要監控的變動成本；遠端畫面經 hbbr 中繼時會產生較多網路輸出。 |

管理費額度只涵蓋符合資格的叢集管理費，不涵蓋運算、磁碟、Load Balancer、IPv4 與網路輸出。請用 [Google Cloud Pricing Calculator](https://cloud.google.com/products/calculator) 依 `$REGION`、預估連線時數與流量估算，並以 [GKE 定價](https://cloud.google.com/kubernetes-engine/pricing?hl=zh-tw)、[Cloud Load Balancing／網路定價](https://cloud.google.com/vpc/network-pricing) 及 [Persistent Disk 定價](https://cloud.google.com/compute/disks-image-pricing) 為準。

降低費用的優先順序通常是：

1. 先量測 hbbr 的實際中繼流量；提高直接打洞成功率通常比壓低少量 CPU 更有效。
2. 依監控結果調整 `resources.requests`，但不要低到造成 API、MySQL 或 Relay 被 CPU throttling。
3. 不需要 Web Client 時，可移除 21118／21119；這不一定減少 forwarding rule 基本費，但會縮小暴露面。受管模式（`deploy/gke-managed`）已自動從對外 L4 Service 移除 21118／21119，Web Client 經 admin-edge 的 WSS 進入，須在 `rustdesk-managed-secrets` 設定 `RUSTDESK_MANAGED_WS_SECRET`（核心與 admin-edge 共用），見[受管模式部署指南](managed-deployment.md)。
4. 不再使用時要刪除 Load Balancer、固定 IP、磁碟與叢集，避免空閒資源持續計費。

### WebSocket 反代

`admin-edge`（Caddy）已直接反代 `/ws/id` → `rustdesk-core-ws:21118` 與 `/ws/relay` → `rustdesk-core-ws:21119`（見 `deploy/gke/admin-edge.yaml.example` 與 `workloads.yaml` 新增的 `rustdesk-core-ws` ClusterIP Service）。這讓 Web 用戶端與自訂用戶端（`allow-websocket=Y`）可經 `wss://<domain>/ws/id` 與 `/ws/relay` 連線。

### Web 用戶端自架（/web）

`web` 映像的 nginx 已加入 `/web/` 路由。在 `web/webclient/` 放入建置好的 RustDesk Web 用戶端（執行 `scripts/fetch-web-client.sh`，從 rustdesk 原始碼以 `flutter build web` 產出），重建 web 映像後，瀏覽器可經 `https://<domain>/web` 使用瀏覽器版用戶端。

## 14. 備份

### MySQL 邏輯備份

在 Cloud Shell 執行：

```bash
kubectl -n rustdesk exec deployment/mysql -- sh -c \
  'exec mysqldump -u root --password="$MYSQL_ROOT_PASSWORD" --single-transaction --routines --triggers rustdesk' \
  > rustdesk-mysql-$(date +%F).sql
```

### RustDesk 金鑰與 SQLite 資料

```bash
kubectl -n rustdesk exec deployment/rustdesk-core -c rustdesk-server -- \
  tar czf - -C /data . > rustdesk-core-$(date +%F).tar.gz
```

至少要安全保存 `id_ed25519`、`id_ed25519.pub` 與 MySQL 備份。遺失或更換 RustDesk 金鑰後，所有用戶端都必須更新 Key。

正式環境建議再建立定期 Persistent Disk snapshot 或改用具自動備份／高可用能力的 Cloud SQL。

## 15. 更新與回復

日常 Docker Image 更新、驗證及回復的完整操作流程，請參考 [GKE Docker Image 更新與回復手冊](GKE_DOCKER_IMAGE_UPDATE.md)。

目前 RustDesk core 固定為官方 `rustdesk-server-s6:1.1.16`；API／Web 則固定到已驗證的 image digest。即使 Docker Hub 的 `latest` 更新，GKE 也不會在未修改 Deployment 時自行換版。

更新前先備份，以 `docker buildx imagetools inspect IMAGE:TAG` 找出新版 `linux/amd64` digest，修改 `deploy/gke/workloads.yaml` 的 `image` 後再執行：

```bash
kubectl apply -f deploy/gke/workloads.yaml
kubectl -n rustdesk rollout status deployment/api --timeout=10m
kubectl -n rustdesk rollout status deployment/web --timeout=10m
kubectl -n rustdesk rollout status deployment/rustdesk-core --timeout=10m
```

更新 RustDesk core 時，只需更新 s6 all-in-one 映像，內含的 `hbbs` 與 `hbbr` 會保持同版。`Recreate` 策略會產生短暫中斷，但可避免兩個 Pod 同時寫同一個 ReadWriteOnce 磁碟。

API 因 `geoip-data` 使用 ReadWriteOnce，也採用 `Recreate` 策略；更新 API 時會有短暫的 API／後台資料請求中斷，Web 靜態頁本身仍可載入。

API 的 GeoIP 資料庫保存在獨立的 `geoip-data` PVC。更新後可用下列指令確認檔案仍在；正常情況 API 會載入既有檔案，只有資料不存在或超過一週才會更新下載：

```bash
kubectl -n rustdesk exec deployment/api -- \
  sha256sum /data/geoip/GeoLite2-Country.mmdb
```

若新版應用有問題，可回復前一版 Deployment：

```bash
kubectl -n rustdesk rollout undo deployment/api
kubectl -n rustdesk rollout undo deployment/web
kubectl -n rustdesk rollout undo deployment/rustdesk-core
```

資料庫 schema 若已由新版修改，單純回復映像不一定足夠，因此備份仍是必要步驟。

## 16. 常見問題

### Pod 一直 Pending

```bash
kubectl -n rustdesk describe pod POD_NAME
kubectl -n rustdesk get pvc
kubectl get storageclass standard-rwo
```

常見原因是 Persistent Disk 尚未配置、區域資源不足，或叢集版本／Autopilot policy 不接受某項設定。

### API 一直重新啟動

```bash
kubectl -n rustdesk logs deployment/api --previous
kubectl -n rustdesk logs deployment/mysql
```

先確認 MySQL Ready，再確認 `DATABASE_URL` Secret 存在。首次啟動時 API 會自動建表與建立管理員。

### L4 Service 沒有 EXTERNAL-IP

```bash
kubectl -n rustdesk describe service rustdesk-hbbs-tcp
kubectl -n rustdesk describe service rustdesk-hbbs-udp
kubectl -n rustdesk describe service rustdesk-hbbr-tcp
kubectl -n rustdesk describe service rustdesk-admin-edge

gcloud compute addresses describe rustdesk-server-ip \
  --region="$REGION"
```

確認固定 IP 與叢集位於同一區域、都是 Premium tier，並確認叢集版本符合要求。四個 Service 的「protocol + port」組合不可互相重疊；TCP 與 UDP 可以使用相同埠號。

### Caddy 無法取得 HTTPS 憑證

```bash
kubectl -n rustdesk logs deployment/rustdesk-admin-edge --tail=200
kubectl -n rustdesk get service rustdesk-admin-edge
dig +short "$PUBLIC_DOMAIN"
```

最常見原因是 DNS 尚未指向 `rustdesk-server-ip`、Cloudflare Proxy 尚未關閉，或 `80/443` 的 Service 還在建立。修正後 Caddy 會自動重試。

### RustDesk 顯示 Key mismatch

重新取得公鑰，確認控制端與被控端填的是完全相同的值：

```bash
kubectl -n rustdesk exec deployment/rustdesk-core -c rustdesk-server -- \
  cat /data/id_ed25519.pub

kubectl -n rustdesk logs deployment/rustdesk-core \
  -c rustdesk-server --tail=200
```

不要刪除 `rustdesk-data` PVC；刪除後會重新產生金鑰。

### 後台能開啟，但 RustDesk 帳號登入失敗

確認用戶端的 API 伺服器是完整的 `https://$PUBLIC_DOMAIN`，不要自行加 `/api`。

## 17. 完整移除

> **警告：以下操作會刪除服務與資料。** 若刪除 `rustdesk` Namespace，MySQL、RustDesk 與 GeoIP PVC 對應的磁碟預設也會被回收。請先完成備份。

先刪除對外資源，讓 GKE 清除 Load Balancer：

```bash
kubectl -n rustdesk delete service \
  rustdesk-hbbs-tcp rustdesk-hbbs-udp rustdesk-hbbr-tcp rustdesk-admin-edge
```

確認相關 forwarding rules 已消失後，再刪除 Namespace、叢集與固定 IP：

```bash
kubectl delete namespace rustdesk

gcloud container clusters delete "$CLUSTER_NAME" \
  --location="$REGION"

gcloud compute addresses delete rustdesk-server-ip \
  --region="$REGION"
```

最後到 Google Cloud Billing 報表確認沒有遺留的 Persistent Disk、Load Balancer、Snapshot 或外部 IP。

## 官方參考資料

- [Google Kubernetes Engine 定價](https://cloud.google.com/kubernetes-engine/pricing?hl=zh-tw)
- [建立 GKE Autopilot 叢集](https://cloud.google.com/kubernetes-engine/docs/how-to/creating-an-autopilot-cluster)
- [GKE LoadBalancer Service 參數與共用固定 IP](https://cloud.google.com/kubernetes-engine/docs/concepts/service-load-balancer-parameters)
- [Caddy Automatic HTTPS](https://caddyserver.com/docs/automatic-https)
- [GKE Persistent Volume](https://cloud.google.com/kubernetes-engine/docs/concepts/persistent-volumes)
- [RustDesk Server OSS Docker 與連接埠](https://rustdesk.com/docs/en/self-host/rustdesk-server-oss/docker/)
- [RustDesk Server s6 all-in-one 映像](https://hub.docker.com/r/rustdesk/rustdesk-server-s6)
- [RustDesk 用戶端設定](https://rustdesk.com/docs/en/self-host/client-configuration/)
