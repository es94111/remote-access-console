# Rust API 伺服器 - 多階段建置
# 階段 1: 編譯
FROM rust:1.100.1-trixie AS builder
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
# 基礎映像釘版：trixie-20261123-slim（2026-12-13 以 Docker Hub API 查核，
# digest 即當時 trixie-slim 所指內容）。
FROM debian:trixie-20261123-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS runtime-libraries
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

# 基礎映像釘版：不用 :latest，改用 Debian 13 世代的 nonroot 變體
# （預設使用者即 nonroot，uid 65532）。digest 釘版待發版時補：
# 下一版建置前以 `docker buildx imagetools inspect
# gcr.io/distroless/base-nossl-debian13:nonroot` 取得當時 digest 再釘死。
FROM gcr.io/distroless/base-nossl-debian13:nonroot
COPY --from=runtime-libraries /runtime/ /
COPY --from=builder /build/target/release/rustdesk-api /usr/local/bin/rustdesk-api
EXPOSE 21114
ENV LISTEN_ADDR=0.0.0.0:21114
# 非 root 執行（distroless nonroot 映像預設使用者即 nonroot，此處明示）。
USER nonroot
CMD ["rustdesk-api"]
