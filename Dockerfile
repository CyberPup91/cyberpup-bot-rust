# --- Builder Stage ---
FROM rust:1.89-slim AS builder

WORKDIR /build

RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    cmake \
    g++ \
    pkg-config \
    libopus-dev \
    libssl-dev \
    libfontconfig1-dev \
    libfreetype6-dev \
    lld \
    clang \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./

# Dummy source to cache dependencies
RUN mkdir -p src/commands && \
    echo "pub struct Data {} pub type Error = Box<dyn std::error::Error + Send + Sync>; pub type Context<'a> = poise::Context<'a, Data, Error>; fn main() {}" > src/main.rs && \
    echo "pub fn all() -> Vec<poise::Command<crate::Data, crate::Error>> { vec![] }" > src/commands/mod.rs

# Use persistent BuildKit cache for registry, git, AND target
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target \
    RUSTFLAGS="-C link-arg=-fuse-ld=lld" cargo build --release

# Replace dummy source with real project
RUN rm -rf src
COPY src/ src/

# Only touch main.rs (not every file) and copy binary out of cache mount
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target \
    touch src/main.rs && \
    RUSTFLAGS="-C link-arg=-fuse-ld=lld" cargo build --release && \
    cp /build/target/release/cyberpup-bot /usr/local/bin/cyberpup-bot

# --- Runtime Stage ---
FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libopus0 \
    libssl3 \
    libfontconfig1 \
    libfreetype6 \
    fonts-dejavu-core \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /usr/local/bin/cyberpup-bot /usr/local/bin/cyberpup-bot

CMD ["cyberpup-bot"]