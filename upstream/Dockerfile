FROM rust:1.100.0-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates clang libclang-dev pkg-config python3
WORKDIR /sources
COPY checkout.py sources.json ./
COPY patches ./patches
RUN python3 checkout.py server /build
WORKDIR /build
RUN cargo build --locked --release --bin hbbs --bin hbbr

FROM build AS smoke
COPY tests/managed_wire.rs /build/examples/managed_wire.rs
RUN cargo build --locked --release --example managed_wire

FROM debian:bookworm-slim AS wire-check
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && apt-get clean
COPY --from=smoke /build/target/release/examples/managed_wire /usr/local/bin/
CMD ["managed_wire"]

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && apt-get clean
COPY --from=build /build/target/release/hbbs /build/target/release/hbbr /usr/local/bin/
COPY --from=build /build/LICENSE /usr/share/doc/rustdesk-managed-core/LICENSE
WORKDIR /root
EXPOSE 21115 21116 21116/udp 21117
CMD ["hbbs"]
