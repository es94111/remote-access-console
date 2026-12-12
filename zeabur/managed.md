# Zeabur 受管模式

現有範本可用來保留 MySQL、hbbs 和 hbbr 的磁碟及網路轉發。先在隔離環境備份並測試這項變更。範本的 MySQL 已改用 8.4 LTS（8.0 已於 2026 年 4 月 EOL）；既有 8.0 資料卷升到 8.4 是原地單向升級、不可降回，升級前務必先備份。

| 服務 | 映像與命令 | 需設定 |
| --- | --- | --- |
| hbbs | 使用 `upstream/Dockerfile` 建置的私有映像，命令 `hbbs -k _` | `RUSTDESK_MANAGED_MODE=1`、`RUSTDESK_CORE_API=http://<api 內網主機>:21114`、`RUSTDESK_CORE_TOKEN`；Web Client 另需 `RUSTDESK_MANAGED_WS_SECRET`（hbbr 相同） |
| hbbr | 同一個核心映像，命令 `hbbr -k <hbbs 公開金鑰>` | 與 hbbs 相同的受管環境變數，加上完整對外轉發位址 `RUSTDESK_RELAY_PUBLIC_HOST` |
| api | 使用這個版本的 `api/Dockerfile` 建置私有映像 | `RUSTDESK_CORE_TOKEN`、`ID_SERVER`、HTTPS `API_SERVER`、`HBBS_PUBLIC_KEY`、`RELAY_HOST` |
| web | 使用這個版本的 `web/Dockerfile` 建置私有映像 | 公開 HTTPS 網域沿用既有設定 |

保留 hbbs 的 `/root` 磁碟及既有兩份金鑰，並把對外轉發的 TCP／UDP 21116 位址填入 ID Server。中繼位址須與控制端實際連到的 Zeabur 對外 TCP 轉發位址相同。在主控台設定各中繼的主機與轉發埠，包括預設 `RELAY_HOST`。

原生安裝檔可另外配置 `RUSTDESK_BUILD_TOKEN` 與持久化的 `RUSTDESK_ARTIFACT_DIR`。工作站從私有 HTTPS 入口連到 API。只對主控台公開 Web 服務。

工作站與部署驗收見 [受管模式部署手冊](../docs/managed-deployment.md)。

Web Client（WSS）：不要把 hbbs 21118／hbbr 21119 對外轉發。由終止 TLS 的反向代理把 `/ws/id`、`/ws/relay` 轉到內網的 21118／21119，並注入 `X-Managed-WS-Secret`（與核心的 `RUSTDESK_MANAGED_WS_SECRET` 相同、至少 32 字元）、`X-Real-IP`（瀏覽器真實 IP）與 `X-Forwarded-Proto: https`；未設定密鑰時受管 WebSocket 保持關閉。細節見[受管模式部署手冊](../docs/managed-deployment.md)。
