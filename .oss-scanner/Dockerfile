# Builds Loomfox for Anthropic's OSS Scanner (github.com/anthropics/oss-scanner).
# The scan runs with no network, so everything is fetched here. The desktop app (loomfox-app, GPUI)
# is left out of the build to stay inside the scanner's time limit; its source is still in /src.
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential ca-certificates clang cmake curl git lld pkg-config zsh \
      libssl-dev libsqlite3-dev libzstd-dev \
    && rm -rf /var/lib/apt/lists/*

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none

COPY . /src
WORKDIR /src

# rust-toolchain.toml pins the compiler; this installs it while the network is up.
RUN rustup show active-toolchain || rustup toolchain install

ARG CARGO_BUILD_JOBS=4
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} \
    RUSTFLAGS="-C force-frame-pointers=yes"

RUN cargo fetch --locked

ENV CARGO_NET_OFFLINE=true

RUN cargo build --locked --workspace --exclude loomfox-app --all-targets

# Tests write only under temporary folders they make (LOOMFOX_ROOT is set per test). Each CLI test
# starts a session host and stub agents, so a few at a time keeps memory in bounds.
ENV RUST_TEST_THREADS=4
RUN cargo test --locked --workspace --exclude loomfox-app
