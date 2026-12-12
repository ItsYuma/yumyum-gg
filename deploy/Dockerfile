# Multi-stage release build for the YumYum origin API.
# Build from the repository root:
#   docker build -f deploy/Dockerfile -t yumyum-server .

FROM rust:1.100.1-bookworm AS build
WORKDIR /src
COPY rust-toolchain.toml Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --locked -p yumyum-server

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --uid 10001 yumyum \
    && mkdir -p /data /snapshots \
    && chown yumyum:yumyum /data /snapshots
COPY --from=build /src/target/release/yumyum-server /usr/local/bin/yumyum-server
USER yumyum
WORKDIR /data
EXPOSE 8080
ENV BIND_ADDR=0.0.0.0:8080 \
    DATABASE_PATH=/data/yumyum.db \
    SNAPSHOT_DIR=/snapshots \
    SNAPSHOT_POLL_SECS=30 \
    MAX_RAM_CACHE_MB=512
VOLUME ["/data", "/snapshots"]
ENTRYPOINT ["yumyum-server"]
