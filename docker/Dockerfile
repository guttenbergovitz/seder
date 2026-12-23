# Builder stage
FROM rust:1.100.1-bookworm AS builder

WORKDIR /build

# Copy workspace sources (including default theme template embedded at compile time)
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY themes/ themes/

# Build release binary
RUN cargo build --release --locked --bin seder

# Strip binary
RUN strip target/release/seder

# Runtime stage
FROM debian:bookworm-slim

RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates && \
    rm -rf /var/lib/apt/lists/* && \
    groupadd --system seder && \
    useradd --system --gid seder --home-dir /data --no-create-home --shell /usr/sbin/nologin seder && \
    mkdir -p /data /usr/share/doc/seder && \
    chown seder:seder /data

COPY --from=builder /build/target/release/seder /usr/local/bin/seder
RUN ln -s /usr/local/bin/seder /api

COPY LICENSE LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md /usr/share/doc/seder/
COPY crates/api/src/admin/assets/fonts/DM-Sans-OFL.txt \
     crates/api/src/admin/assets/fonts/DM-Serif-Text-OFL.txt \
     crates/api/src/admin/assets/fonts/DM-Mono-OFL.txt \
     /usr/share/doc/seder/

ENV HOST=0.0.0.0
ENV PORT=3000
ENV DATABASE_URL=/data/seder.db

WORKDIR /data
USER seder

EXPOSE 3000

CMD ["seder"]
