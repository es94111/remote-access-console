# TypeScript 管理後台 - 建置靜態資源
FROM node:26.13.1-bookworm AS builder
WORKDIR /build
COPY package.json package-lock.json ./
RUN npm ci
COPY . .
RUN npm run build

# nginx 伺服
FROM nginx:alpine
RUN apk upgrade --no-cache
COPY --from=builder /build/dist /usr/share/nginx/html
# Web 用戶端自架（/web）：若 web/webclient/ 存在則一併複製（見 scripts/fetch-web-client.sh）
COPY webclient /usr/share/nginx/html/webclient
# 反代 /api 到 Rust API 伺服器
COPY nginx.conf /etc/nginx/conf.d/default.conf
EXPOSE 80
