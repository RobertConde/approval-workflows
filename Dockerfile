# --- Build stage ---
FROM rust:1.85-bookworm AS builder
WORKDIR /app

# Cache dependencies separately from source code.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo "fn main() {}" > src/main.rs
RUN cargo build --release --locked
# Remove only our binary artifacts so deps stay cached.
RUN rm -f target/release/deps/approval_workflows* target/release/approval-workflows

COPY src ./src
RUN cargo build --release --locked

# --- Runtime stage ---
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libssl3 \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/approval-workflows /usr/local/bin/

WORKDIR /app
CMD ["approval-workflows"]
