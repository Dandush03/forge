# `jobs-server` — the queue API as a container.
#
# forge is a library first, and this is the one thing in it that runs on its own: the
# axum router from `forge-jobs-api`, served over HTTP against Postgres. It exists so a
# consuming app can bring the queue API up as a service beside its own stack instead of
# waiting for that app to link the crate.
#
# ⚠️ **The router this serves is unauthenticated**, and several of its routes delete
# rows — `forge_jobs_api::build` says so in its own doc comment. `JOBS_API_BIND`
# defaults to `0.0.0.0:8787` here because a container's own loopback is not reachable
# through a published port, so binding loopback inside would publish nothing. The
# safety therefore has to come from the *publish*: scope it to `127.0.0.1` on the host,
# or put an authenticating proxy in front. Do not publish this on a wildcard.
#
# Both stages are pinned to the same Debian. A binary built on trixie will not start on
# bookworm — the glibc is older — and the failure is at container start, not at build.

# syntax=docker/dockerfile:1.7
FROM rust:1.97-slim-trixie AS builder

WORKDIR /src
COPY . .

# The cargo registry and `target/` are cache mounts, so a one-line change recompiles
# one crate rather than the whole graph. A cache mount is not part of the image, so the
# binary has to be copied out of it inside this same layer — after the mount is gone
# there is nothing left to copy.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release -p forge-jobs-api --bin jobs-server --features postgres \
    && cp /src/target/release/jobs-server /jobs-server

FROM debian:trixie-slim

# `curl` is here for the healthcheck and nothing else. `ca-certificates` is for a
# Postgres reached over TLS; a local one does not need it, but a staging one does, and
# the failure without it is an opaque handshake error.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

# Not root. The process needs no filesystem beyond its own binary: with
# `QUEUE_BACKEND=postgres` the queue lives in the database, so there is nothing to own.
RUN useradd --system --create-home --shell /usr/sbin/nologin forge
USER forge

COPY --from=builder /jobs-server /usr/local/bin/jobs-server

ENV QUEUE_BACKEND=postgres \
    JOBS_API_BIND=0.0.0.0:8787 \
    RUST_LOG=info

EXPOSE 8787

# `/health` is a static liveness check that does not touch storage — deliberately, so a
# database that is merely slow does not read as a dead process.
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=6 \
    CMD curl -fsS http://127.0.0.1:8787/health || exit 1

ENTRYPOINT ["/usr/local/bin/jobs-server"]
