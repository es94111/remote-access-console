# TypeScript 管理後台 - 建置靜態資源
FROM node:26.15.0-bookworm AS builder
WORKDIR /build
COPY package.json package-lock.json ./
RUN npm ci
COPY . .
RUN npm run build

# nginx 伺服
# 基礎映像釘版：nginx:1.29-alpine（2026-12-13 以 Docker Hub API 查核存在，
# digest 即當時 1.29-alpine 所指內容）。
FROM nginx:1.29-alpine@sha256:5616878291a2eed594aee8db4dade5878cf7edcb475e59193904b198d9b830de
# 注意：此處刻意不設 `USER nginx`。nginx master 需 root 才能綁定 80 埠；
# worker 進程由映像內建的主設定以 nginx 使用者執行。改 USER nginx 須同時
# 把 listen 改為 8080 以上非特權埠並同步改 Compose / GKE / Zeabur 的對應
# 埠號，屬較大改動，列為後續工作；第二輪建置時請以 `docker exec ps` 驗證
# worker 確以 nginx 使用者執行。
RUN apk upgrade --no-cache
COPY --from=builder /build/dist /usr/share/nginx/html
# Web 用戶端自架（/web）：若 web/webclient/ 存在則一併複製（見 scripts/fetch-web-client.sh）
COPY webclient /usr/share/nginx/html/webclient
# 反代 /api 到 Rust API 伺服器
COPY nginx.conf /etc/nginx/conf.d/default.conf
EXPOSE 80
