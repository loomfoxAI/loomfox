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

# Test binaries are compiled here so the scanner can run them offline. They are not run during the
# build: on Linux a few still fail (process-group kill, two git checks on git 2.43), which are known
# bugs to fix. Run them with: RUST_TEST_THREADS=4 cargo test --workspace --exclude loomfox-app
# (a_stale_host_is_swapped_and_its_sessions_resume_in_place kills the test runner on Linux: --skip it).
RUN cargo test --locked --workspace --exclude loomfox-app --no-run
