# syntax=docker/dockerfile:1.7
#
# The Loomfox Cloud computer's image: `loomfox` and the machine agent (`loomfox-machine`) on a
# small Debian, with git and the agent CLIs. Built from the repository root:
#
#   docker build -f machine/Dockerfile -t loomfox-machine .
#
# No secret is ever in the image: the machine gets its one-time enrollment code at boot and
# keeps its sign-in on the persistent disk (/data). See machine/README.md.

ARG RUST_IMAGE=rust:1.100.0-slim-trixie
ARG RUNTIME_IMAGE=debian:trixie-slim

FROM ${RUST_IMAGE} AS build
# A C compiler for the bundled SQLite and ring; git for the workspace's git dependencies.
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential ca-certificates git pkg-config \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
# The build id `loomfox --version` and the session host report (`version+sha`); without one it
# is the bare version, as there is no .git in the build context.
ARG LOOMFOX_BUILD_ID=
ENV LOOMFOX_BUILD_ID=${LOOMFOX_BUILD_ID} CARGO_NET_GIT_FETCH_WITH_CLI=true CARGO_TERM_COLOR=never
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p loomfox -p loomfox-machine \
 && install -D -m 0755 target/release/loomfox /out/loomfox \
 && install -D -m 0755 target/release/loomfox-machine /out/loomfox-machine

FROM ${RUNTIME_IMAGE}
# The agent CLIs the bots run, pinned. They are installed here and never run while building.
ARG CLAUDE_CODE_VERSION=2.1.357
ARG CODEX_VERSION=0.180.0
RUN apt-get update \
 && apt-get install -y --no-install-recommends bash ca-certificates git nodejs npm openssh-client procps tini \
 && rm -rf /var/lib/apt/lists/* \
 && npm install -g --no-fund --no-audit --no-update-notifier \
      "@anthropic-ai/claude-code@${CLAUDE_CODE_VERSION}" "@openai/codex@${CODEX_VERSION}" \
 && npm cache clean --force \
 && rm -rf /root/.npm
# The agent user: the session host and every agent run as it, never as root. The machine
# agent itself runs as root, so the machine's sign-in (root's alone) is out of the agents'
# reach. /etc/loomfox is root's alone for the same reason: an agent that could write there
# could plant a link where the enrollment code lands and read it, or delete it. The provider
# writes the code as root; the agent reads only a root-owned file nobody else can read.
RUN groupadd --gid 1000 loomfox \
 && useradd --uid 1000 --gid 1000 --home-dir /data/home --no-create-home --shell /bin/bash loomfox \
 && install -d -m 0700 /etc/loomfox \
 && install -d -m 0755 /data
COPY --from=build /out/ /usr/local/bin/
ENV LANG=C.UTF-8 \
    LOOMFOX_DATA_DIR=/data \
    LOOMFOX_MACHINE_UID=1000 \
    LOOMFOX_MACHINE_GID=1000 \
    LOOMFOX_MACHINE_USER=loomfox
# The persistent disk: everything outside it is gone after a stop.
VOLUME ["/data"]
# tini reaps the programs the session host's sessions leave behind and passes SIGTERM on.
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/loomfox-machine"]
