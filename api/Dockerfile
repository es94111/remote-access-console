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

# 只加入動態連結所需的 GCC 執行期套件，保留 Debian 套件資料供掃描。
FROM debian:trixie-slim AS runtime-libraries
WORKDIR /tmp
RUN set -eu; \
    apt-get update; \
    apt-get download gcc-14-base libgcc-s1; \
    mkdir -p /runtime/var/lib/dpkg/status.d /runtime/usr/bin; \
    for archive in ./*.deb; do \
        package="$(dpkg-deb --field "$archive" Package)"; \
        dpkg-deb --extract "$archive" /runtime; \
        { dpkg-deb --field "$archive"; printf 'Status: install ok installed\n'; } \
            > "/runtime/var/lib/dpkg/status.d/$package"; \
    done; \
    ln -s /usr/local/bin/rustdesk-api /runtime/usr/bin/wget

FROM gcr.io/distroless/base-nossl-debian13:latest
COPY --from=runtime-libraries /runtime/ /
COPY --from=builder /build/target/release/rustdesk-api /usr/local/bin/rustdesk-api
EXPOSE 21114
ENV LISTEN_ADDR=0.0.0.0:21114
CMD ["rustdesk-api"]
