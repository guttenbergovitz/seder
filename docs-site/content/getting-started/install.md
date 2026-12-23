+++
title = "Install"
description = "Get Seder from a release archive, from Docker Compose or from source, and check the binary before you run it."
weight = 2
+++

Pick one way to run Seder. The [quick start](@/getting-started/quick-start.md) shows the first
run after you have the code or the binary.

| Way | Good for | You need |
| --- | --- | --- |
| Release archive | Servers, and trying Seder out | Linux x86_64 with glibc, or macOS on Apple silicon or Intel. No Rust. |
| Docker Compose | Development with PostgreSQL | Docker and [Task](https://taskfile.dev) |
| Build from source | Contributors, and other platforms | A Rust toolchain. The version is pinned in `rust-toolchain.toml`, and `rustup` installs it. |

## Release archive

Each release on [GitHub](https://github.com/guttenbergovitz/seder/releases) has one archive per
platform, a `.sha256` file for it, and a `SHA256SUMS` file for all of them. The targets are
`x86_64-unknown-linux-gnu`, `aarch64-apple-darwin` and `x86_64-apple-darwin`.

Download the archive and its checksum for your platform (replace `VERSION` with the
latest tag from [GitHub Releases](https://github.com/guttenbergovitz/seder/releases)),
and check it before you extract it:

```sh
VERSION=v0.51.0
TARGET=aarch64-apple-darwin
curl -LO "https://github.com/guttenbergovitz/seder/releases/download/${VERSION}/seder-${VERSION}-${TARGET}.tar.gz"
curl -LO "https://github.com/guttenbergovitz/seder/releases/download/${VERSION}/SHA256SUMS"
grep "seder-${VERSION}-${TARGET}.tar.gz" SHA256SUMS | shasum -a 256 -c -
tar -xzf "seder-${VERSION}-${TARGET}.tar.gz"
./seder --version
```

{% notice() %}
Commands introduced after `v0.51.0` (such as `seder verify` and `seder codegen json-schema`)
are available on `main` when building from source below, and ship in the next tagged release.
{% end %}

On Linux, use `sha256sum -c -` in place of `shasum -a 256 -c -`. The check must print `OK`.
Do not run the binary if it does not.

The archive holds only the `seder` binary. The admin pages are inside it, but two things are
not:

- **The public HTML template.** The deprecated server-rendered routes read
  `themes/default/templates/record.html` from disk on each request. Without the file, those
  routes return `500`. Either set `ENABLE_PUBLIC_HTML=0`, if your front end serves every public
  URL, or copy the file from the source tree and set `TEMPLATE_PATH` to it.
- **Your content model.** Run `seder init` in the project directory. It writes a starter
  `contenttypes.yaml` and a `.env.example`.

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
