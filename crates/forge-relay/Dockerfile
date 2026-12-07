# `forge-relay` — the durable public queue server as a container.
#
# Built from the repository root, like the workspace Dockerfile:
#
#     docker build -f crates/forge-relay/Dockerfile -t forge-relay .
#
# Same shape as the root `Dockerfile` (jobs-server): a cached cargo build on
# trixie, then a non-root trixie-slim runtime. Postgres-only — forge-jobs is
# built without SQLite, so the builder needs no libsqlite3/pkg-config; ring's
# C/asm is covered by the compiler the rust image already carries.
#
# The routes come from a TOML file mounted at /etc/forge-relay/relay.toml (or
# wherever FORGE_RELAY_CONFIG points); secrets come from the environment
# variables that file names. Only the public listener (8080: the routes,
# /livez, /readyz) is exposed. The optional operations listener
# (`FORGE_RELAY_OPS_LISTEN`, bearer token) must stay on a private network and
# is never published here.

FROM rust:1.97-slim-trixie AS builder

WORKDIR /src
COPY . .

RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release -p forge-relay --bin forge-relay \
    && cp /src/target/release/forge-relay /forge-relay

FROM debian:trixie-slim

# `ca-certificates` for an https destination and a TLS Postgres; `curl` only
# for the healthcheck.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --system --create-home --shell /usr/sbin/nologin relay
USER relay

COPY --from=builder /forge-relay /usr/local/bin/forge-relay

ENV FORGE_RELAY_CONFIG=/etc/forge-relay/relay.toml \
    FORGE_RELAY_LISTEN=0.0.0.0:8080 \
    RUST_LOG=info,forge_jobs=warn,sqlx=warn

EXPOSE 8080

# Liveness only. Readiness (/readyz) is for the load balancer: it writes to the
# regional database, and a container healthcheck restarting on a database
# outage would only add churn.
HEALTHCHECK --interval=10s --timeout=3s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/livez || exit 1

# SIGTERM stops new requests, then drains in-flight deliveries for up to
# `shutdown_timeout_secs`; give the container at least that long.
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/forge-relay"]
