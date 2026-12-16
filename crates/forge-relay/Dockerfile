# `forge-relay` — the durable public queue server as a container with no OS.
#
# Built from the repository root:
#
#     docker build -f crates/forge-relay/Dockerfile -t forge-relay .
#
# The image is one statically linked binary (musl) on `scratch`: no shell, no
# package manager, no libc to patch, about 15 MB. Nothing else is needed at run
# time — TLS to the destination and to Postgres uses rustls with its bundled
# webpki roots, so there is no CA bundle to install either. The same image runs
# under Docker or as a Proxmox VE application container (an OCI image imported
# as an LXC template), with the binary as PID 1.
#
# Built natively per architecture (amd64 → x86_64-unknown-linux-musl, arm64 →
# aarch64-unknown-linux-musl); musl-tools supplies the C compiler aws-lc needs.
#
# The routes come from a TOML file mounted at /etc/forge-relay/relay.toml (or
# wherever FORGE_RELAY_CONFIG points). Secrets come from the environment
# variables that file names or, better, from same-named files in a read-only
# tmpfs mounted at FORGE_RELAY_SECRETS_DIR (see the README). Only the public
# listener (8080: the routes, /livez, /readyz) is exposed. The optional
# operations listener (FORGE_RELAY_OPS_LISTEN, bearer token) must stay on a
# private network and is never published here.
#
# There is no HEALTHCHECK: the image has nothing to run one with. Liveness
# (/livez) and readiness (/readyz) are probed from outside — by the load
# balancer and by Prometheus — which is where a decision to restart or to stop
# routing belongs anyway.

FROM rust:1.100-slim-trixie AS builder

ARG TARGETARCH
RUN apt-get update \
    && apt-get install -y --no-install-recommends musl-tools \
    && rm -rf /var/lib/apt/lists/*
# rust-toolchain.toml pins the toolchain; the musl target must be added to
# that one, so the file is in place (and the workdir set) before rustup runs.
WORKDIR /src
COPY rust-toolchain.toml .
RUN case "${TARGETARCH:-amd64}" in \
        amd64) echo x86_64-unknown-linux-musl ;; \
        arm64) echo aarch64-unknown-linux-musl ;; \
        *) echo "unsupported TARGETARCH ${TARGETARCH}" >&2; exit 1 ;; \
    esac > /rust-target \
    && rustup target add "$(cat /rust-target)"

COPY . .

RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release --locked -p forge-relay --bin forge-relay --target "$(cat /rust-target)" \
    && cp "/src/target/$(cat /rust-target)/release/forge-relay" /forge-relay

# A one-line passwd and group naming the image's user. Nothing in the relay reads them, but runtimes resolve
# the user through them: Proxmox VE refuses to create a container from an image without /etc/passwd, and
# tools that print the user show a name instead of a bare number.
RUN printf 'relay:x:65532:65532:forge-relay:/nonexistent:/sbin/nologin\n' > /passwd \
    && printf 'relay:x:65532:\n' > /group \
    && : > /resolv.conf && : > /hosts

FROM scratch

COPY --from=builder /forge-relay /forge-relay
COPY --from=builder /passwd /etc/passwd
COPY --from=builder /group /etc/group
# Empty resolv.conf and hosts for the runtime to fill. Docker and Kubernetes mount their own over them, but
# Proxmox VE application containers only write the nameserver into a file the image already has: without one
# the relay has no resolver, and any destination named by host fails to connect.
COPY --from=builder /resolv.conf /etc/resolv.conf
COPY --from=builder /hosts /etc/hosts

ENV FORGE_RELAY_CONFIG=/etc/forge-relay/relay.toml \
    FORGE_RELAY_LISTEN=0.0.0.0:8080 \
    RUST_LOG=info,forge_jobs=warn,sqlx=warn

# Non-root, by number (the passwd above names it `relay`).
USER 65532:65532
EXPOSE 8080

# SIGTERM stops new requests, then drains in-flight deliveries for up to
# `shutdown_timeout_secs`; give the container at least that long.
STOPSIGNAL SIGTERM
ENTRYPOINT ["/forge-relay"]
