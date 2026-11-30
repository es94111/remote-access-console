# Rust API 伺服器 - 多階段建置
# 階段 1: 編譯
FROM rust:1.100.0-trixie AS builder
WORKDIR /build
# 先複製 Cargo 檔以利用快取
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src && echo "fn main() {}" > src/main.rs && echo "" > src/lib.rs \
    && cargo build --locked --release
# 複製實際原始碼
COPY src ./src
# 重新建置（因 lib 名稱不同需 touch）
RUN touch src/main.rs src/lib.rs \
    && cargo build --locked --release

# 階段 2: 執行環境
FROM debian:trixie-slim
RUN apt-get update \
    && apt-get upgrade -y \
    && apt-get install -y --no-install-recommends ca-certificates wget \
    && rm -rf /var/lib/apt/lists/*
COPY --from=builder /build/target/release/rustdesk-api /usr/local/bin/rustdesk-api
EXPOSE 21114
ENV LISTEN_ADDR=0.0.0.0:21114
CMD ["rustdesk-api"]
