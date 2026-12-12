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

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get upgrade -y \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

FROM runtime AS wire-check
COPY --from=smoke /build/target/release/examples/managed_wire /usr/local/bin/
CMD ["managed_wire"]

FROM runtime
COPY --from=build /build/target/release/hbbs /build/target/release/hbbr /usr/local/bin/
COPY --from=build /build/LICENSE /usr/share/doc/rustdesk-managed-core/LICENSE
COPY patches /usr/share/doc/rustdesk-managed-core/source/patches
COPY sources.json checkout.py /usr/share/doc/rustdesk-managed-core/source/
WORKDIR /root
EXPOSE 21115 21116 21116/udp 21117
CMD ["hbbs"]
