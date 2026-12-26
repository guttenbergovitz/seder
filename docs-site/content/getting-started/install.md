+++
title = "Install"
description = "Get Seder from a release archive, a container image, Docker Compose or source, and check the binary before you run it."
weight = 2
+++

Pick one way to run Seder. The [quick start](@/getting-started/quick-start.md) shows the first
run after you have the code or the binary.

| Way | Good for | You need |
| --- | --- | --- |
| Release archive | Servers, and trying Seder out | Linux x86_64 or ARM64 (after 0.58.0) with glibc, or macOS on Apple silicon or Intel. No Rust. |
| Container image | Servers that run containers | Docker or another OCI runtime, x86_64 or ARM64. Published after 0.58.0 |
| Docker Compose | Development with PostgreSQL | Docker and [Task](https://taskfile.dev) |
| Build from source | Contributors, and other platforms | A Rust toolchain. The version is pinned in `rust-toolchain.toml`, and `rustup` installs it. |

## Release archive

Each release on [GitHub](https://github.com/guttenbergovitz/seder/releases) has one archive per
platform, a `.sha256` file for it, and a `SHA256SUMS` file for all of them. The targets are
`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin` and
`x86_64-apple-darwin`. The Linux ARM64 archive is published for releases after 0.58.0.

Download the archive and its checksum for your platform (replace `VERSION` with the
latest tag from [GitHub Releases](https://github.com/guttenbergovitz/seder/releases)),
and check it before you extract it:

```sh
VERSION=v0.58.0
TARGET=aarch64-apple-darwin
curl -LO "https://github.com/guttenbergovitz/seder/releases/download/${VERSION}/seder-${VERSION}-${TARGET}.tar.gz"
curl -LO "https://github.com/guttenbergovitz/seder/releases/download/${VERSION}/SHA256SUMS"
grep "seder-${VERSION}-${TARGET}.tar.gz" SHA256SUMS | shasum -a 256 -c -
tar -xzf "seder-${VERSION}-${TARGET}.tar.gz"
./seder --version
```

On Linux, use `sha256sum -c -` in place of `shasum -a 256 -c -`. The check must print `OK`.
Do not run the binary if it does not.

The archive contains the `seder` binary alongside `LICENSE`, `LICENSE-MIT`,
`LICENSE-APACHE`, `THIRD-PARTY-NOTICES.md`, and the embedded DM font OFL texts.
Each GitHub Release also publishes `SHA256SUMS`, a CycloneDX 1.5 SBOM
(`seder-${VERSION}.cdx.json`), and GitHub build provenance attestations. Both the admin interface and the default
fallback template for the deprecated public HTML routes (`themes/default/templates/record.html`)
are embedded inside the binary, so it runs standalone without a `themes/` directory on disk.
You only need your content model:

- **Your content model.** Run `seder init` in the project directory. It writes a starter
  `contenttypes.yaml` and a `.env.example`.
- **Optional custom HTML template.** Set `ENABLE_PUBLIC_HTML=0` when your frontend serves
  every public URL, or point `TEMPLATE_PATH` at a custom MiniJinja template if you want to
  override the embedded default.

## Container image

Releases after 0.58.0 publish one image for x86_64 and ARM64 to the GitHub Container Registry,
tagged with the version (without the `v`) and `latest`. Up to 0.58.0, build the image from the
repository with `docker build -f docker/Dockerfile -t seder .`.

```sh
docker pull ghcr.io/guttenbergovitz/seder:latest
```

It runs as a non-root user and keeps its data in `/data`, so mount a volume there. Pin a
version tag on servers, so that an upgrade happens only when you choose it.

## Docker Compose

```sh
task dev
```

This runs `docker compose -f docker/docker-compose.yml up`. It starts PostgreSQL and Seder on
`http://127.0.0.1:3000`, with the component catalogue at `/design-system`. Use `task --list`
to see the other tasks. The [quick start](@/getting-started/quick-start.md) covers the first
administrator account.

## Build from source

```sh
git clone https://github.com/guttenbergovitz/seder.git
cd seder
cargo build --release --locked --bin seder
./target/release/seder --version
```

Use `--locked` so the build uses the versions in `Cargo.lock`.

## Next

- [Quick start](@/getting-started/quick-start.md): the first run and the first sign-in.
- [Configuration](@/getting-started/configuration.md): every environment variable.
- [Deployment](@/developer-guide/deployment.md): running it for real.
