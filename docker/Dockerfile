# Builder stage
FROM rust:1.100.1-bookworm AS builder

WORKDIR /build

# Copy workspace
COPY Cargo.toml .
COPY Cargo.lock .
COPY crates/ crates/

# Build release binary
RUN cargo build --release --locked --bin seder

# Strip binary
RUN strip target/release/seder

# Runtime stage
FROM debian:bookworm-slim

RUN apt-get update && \
    apt-get install -y ca-certificates && \
    rm -rf /var/lib/apt/lists/*

COPY --from=builder /build/target/release/seder /usr/local/bin/seder
RUN ln -s /usr/local/bin/seder /api

ENV HOST=0.0.0.0
ENV PORT=3000
ENV DATABASE_URL=/data/seder.db

EXPOSE 3000

CMD ["seder"]
