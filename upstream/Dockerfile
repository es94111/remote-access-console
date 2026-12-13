FROM rust:1.100.1-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates clang libclang-dev pkg-config python3
WORKDIR /sources
COPY checkout.py sources.json ./
COPY patches ./patches
RUN python3 checkout.py server /build
WORKDIR /build
RUN cargo build --locked --release --bin hbbs --bin hbbr

FROM build AS smoke
COPY tests/managed_wire.rs /build/examples/managed_wire.rs
RUN cargo test --locked --lib managed_core::tests
RUN cargo build --locked --release --example managed_wire

FROM debian:bookworm-20261123-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS runtime
RUN apt-get update \
    && apt-get upgrade -y \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
# 非 root 執行用的專用使用者（uid/gid 10001）。
RUN groupadd -r rustdesk -g 10001 && useradd -r -g rustdesk -u 10001 -d /home/rustdesk -m rustdesk

FROM runtime AS wire-check
COPY --from=smoke /build/target/release/examples/managed_wire /usr/local/bin/
CMD ["managed_wire"]

FROM runtime
COPY --from=build /build/target/release/hbbs /build/target/release/hbbr /usr/local/bin/
COPY --from=build /build/LICENSE /usr/share/doc/rustdesk-managed-core/LICENSE
COPY patches /usr/share/doc/rustdesk-managed-core/source/patches
COPY sources.json checkout.py /usr/share/doc/rustdesk-managed-core/source/
# 非 root 執行：hbbs/hbbr 以專用使用者 rustdesk（uid 10001）執行，金鑰寫入
# WORKDIR。注意：原 WORKDIR /root 已改為 /home/rustdesk；單獨執行本映像時
# 金鑰改落在 /home/rustdesk。受管部署皆以 workingDir 覆寫回持久化目錄：
# GKE 以 workingDir: /data（見 deploy/gke-managed/core.yaml），
# Compose 以 working_dir: /root（見 docker-compose.managed.yml，N-1）。
# 勿移除任一覆寫，否則重啟後金鑰遺失。
WORKDIR /home/rustdesk
USER rustdesk
EXPOSE 21115 21116 21116/udp 21117
CMD ["hbbs"]
