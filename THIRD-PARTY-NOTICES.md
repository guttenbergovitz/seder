# Third-party notices

Seder itself is dual-licensed under `MIT OR Apache-2.0` (see `LICENSE`, `LICENSE-MIT`, and `LICENSE-APACHE`).
Compiled Seder binaries and container images include the third-party components listed below.

## Embedded fonts (SIL Open Font License 1.1)

The Admin UI embeds subsets of the DM font family. Full licence texts are shipped alongside
the font files in `crates/api/src/admin/assets/fonts/` and in release archives:

- **DM Sans** — SIL Open Font License 1.1 (`DM-Sans-OFL.txt`)
- **DM Serif Text** — SIL Open Font License 1.1 (`DM-Serif-Text-OFL.txt`)
- **DM Mono** — SIL Open Font License 1.1 (`DM-Mono-OFL.txt`)

## Embedded Admin UI JavaScript bundle

The committed `crates/api/src/admin/assets/richtext.js` bundle is built from the following
npm packages (and their transitive ProseMirror dependencies, all MIT-licensed):

| Package | Version | Licence |
| --- | --- | --- |
| `@tiptap/core` | `3.35.2` | `MIT` |
| `@tiptap/extension-link` | `3.35.2` | `MIT` |
| `@tiptap/extension-list` | `3.35.2` | `MIT` |
| `@tiptap/extension-table` | `3.35.2` | `MIT` |
| `@tiptap/pm` | `3.35.2` | `MIT` |
| `@tiptap/starter-kit` | `3.35.2` | `MIT` |

## Rust dependencies (494 crates)

Generated from `Cargo.lock` via `cargo metadata --locked --format-version 1`.
All crate licences are checked in CI against `deny.toml` via `cargo deny --locked check`.

| Crate | Version | Licence | Source |
| --- | --- | --- | --- |
| `adler2` | `2.0.1` | `0BSD OR MIT OR Apache-2.0` | <https://github.com/oyvindln/adler2> |
| `aead` | `0.5.2` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/traits> |
| `aes` | `0.8.4` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/block-ciphers> |
| `aes-gcm` | `0.10.3` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/AEADs> |
| `ahash` | `0.8.17` | `MIT OR Apache-2.0` | <https://github.com/tkaitchuck/ahash> |
| `aho-corasick` | `1.1.4` | `Unlicense OR MIT` | <https://github.com/BurntSushi/aho-corasick> |
| `allocator-api2` | `0.2.22` | `MIT OR Apache-2.0` | <https://github.com/zakarumych/allocator-api2> |
| `android_system_properties` | `0.1.7` | `MIT OR Apache-2.0` | <https://github.com/nical/android_system_properties> |
| `annotate-snippets` | `0.12.18` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/annotate-snippets-rs> |
| `anstyle` | `1.0.15` | `MIT OR Apache-2.0` | <https://github.com/rust-cli/anstyle.git> |
| `anyhow` | `1.0.105` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/anyhow> |
| `argon2` | `0.5.3` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/password-hashes/tree/master/argon2> |
| `arrayvec` | `0.7.9` | `MIT OR Apache-2.0` | <https://github.com/bluss/arrayvec> |
| `ascii_utils` | `0.9.3` | `MPL-2.0` | <https://github.com/tredoe/ascii_utils> |
| `async-graphql` | `7.2.1` | `MIT OR Apache-2.0` | <https://github.com/async-graphql/async-graphql> |
| `async-graphql-axum` | `7.2.1` | `MIT OR Apache-2.0` | <https://github.com/async-graphql/async-graphql> |
| `async-graphql-derive` | `7.2.1` | `MIT OR Apache-2.0` | <https://github.com/async-graphql/async-graphql> |
| `async-graphql-parser` | `7.2.1` | `MIT OR Apache-2.0` | <https://github.com/async-graphql/async-graphql> |
| `async-graphql-value` | `7.2.1` | `MIT OR Apache-2.0` | <https://github.com/async-graphql/async-graphql> |
| `async-io` | `2.6.0` | `Apache-2.0 OR MIT` | <https://github.com/smol-rs/async-io> |
| `async-trait` | `0.1.91` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/async-trait> |
| `asynk-strim` | `0.1.5` | `MIT OR Apache-2.0` | <https://github.com/aumetra/asynk-strim.git> |
| `atomic-waker` | `1.1.2` | `Apache-2.0 OR MIT` | <https://github.com/smol-rs/atomic-waker> |
| `autocfg` | `1.5.1` | `Apache-2.0 OR MIT` | <https://github.com/cuviper/autocfg> |
| `axum` | `0.8.9` | `MIT` | <https://github.com/tokio-rs/axum> |
| `axum-core` | `0.5.6` | `MIT` | <https://github.com/tokio-rs/axum> |
| `base16ct` | `1.0.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats> |
| `base64` | `0.22.1` | `MIT OR Apache-2.0` | <https://github.com/marshallpierce/rust-base64> |
| `base64` | `0.23.1` | `MIT OR Apache-2.0` | <https://github.com/marshallpierce/rust-base64> |
| `base64ct` | `1.8.3` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats> |
| `bit-set` | `0.8.0` | `Apache-2.0 OR MIT` | <https://github.com/contain-rs/bit-set> |
| `bit-vec` | `0.8.0` | `Apache-2.0 OR MIT` | <https://github.com/contain-rs/bit-vec> |
| `bitflags` | `2.13.1` | `MIT OR Apache-2.0` | <https://github.com/bitflags/bitflags> |
| `blake2` | `0.10.6` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/hashes> |
| `blake3` | `1.8.9` | `CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception` | <https://github.com/BLAKE3-team/BLAKE3> |
| `block-buffer` | `0.10.4` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/utils> |
| `block-buffer` | `0.12.1` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/utils> |
| `borrow-or-share` | `0.2.4` | `MIT-0` | <https://github.com/yescallop/borrow-or-share> |
| `bs58` | `0.5.1` | `MIT/Apache-2.0` | <https://github.com/Nullus157/bs58-rs> |
| `bumpalo` | `3.20.3` | `MIT OR Apache-2.0` | <https://github.com/fitzgen/bumpalo> |
| `bytecount` | `0.6.9` | `Apache-2.0/MIT` | <https://github.com/llogiq/bytecount> |
| `bytemuck` | `1.25.2` | `Zlib OR Apache-2.0 OR MIT` | <https://github.com/Lokathor/bytemuck> |
| `byteorder` | `1.5.0` | `Unlicense OR MIT` | <https://github.com/BurntSushi/byteorder> |
| `byteorder-lite` | `0.1.0` | `Unlicense OR MIT` | <https://github.com/image-rs/byteorder-lite> |
| `bytes` | `1.12.1` | `MIT` | <https://github.com/tokio-rs/bytes> |
| `cc` | `1.3.0` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/cc-rs> |
| `cfg-if` | `1.0.4` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/cfg-if> |
| `cfg_aliases` | `0.2.2` | `MIT` | <https://github.com/katharostech/cfg_aliases> |
| `chacha20` | `0.10.2` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/stream-ciphers> |
| `chrono` | `0.4.46` | `MIT OR Apache-2.0` | <https://github.com/chronotope/chrono> |
| `cipher` | `0.4.4` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/traits> |
| `cmov` | `0.5.4` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/utils> |
| `color_quant` | `1.1.0` | `MIT` | <https://github.com/image-rs/color_quant.git> |
| `concurrent-queue` | `2.5.0` | `Apache-2.0 OR MIT` | <https://github.com/smol-rs/concurrent-queue> |
| `const-oid` | `0.10.2` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats> |
| `const-oid` | `0.9.6` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats/tree/master/const-oid> |
| `constant_time_eq` | `0.6.2` | `CC0-1.0 OR MIT-0 OR Apache-2.0` | <https://codeberg.org/cesarb/constant_time_eq> |
| `cookie` | `0.18.4` | `MIT OR Apache-2.0` | <https://github.com/SergioBenitez/cookie-rs> |
| `cookie_store` | `0.22.1` | `MIT OR Apache-2.0` | <https://github.com/pfernie/cookie_store> |
| `core-foundation` | `0.10.1` | `MIT OR Apache-2.0` | <https://github.com/servo/core-foundation-rs> |
| `core-foundation-sys` | `0.8.7` | `MIT OR Apache-2.0` | <https://github.com/servo/core-foundation-rs> |
| `cpubits` | `0.1.1` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/utils> |
| `cpufeatures` | `0.2.17` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/utils> |
| `cpufeatures` | `0.3.0` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/utils> |
| `crc32fast` | `1.5.6` | `MIT OR Apache-2.0` | <https://github.com/srijs/rust-crc32fast> |
| `crossbeam-utils` | `0.8.22` | `MIT OR Apache-2.0` | <https://github.com/crossbeam-rs/crossbeam> |
| `crypto-bigint` | `0.7.12` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/crypto-bigint> |
| `crypto-common` | `0.1.7` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/traits> |
| `crypto-common` | `0.2.2` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/traits> |
| `ctr` | `0.9.2` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/block-modes> |
| `ctutils` | `0.4.9` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/utils> |
| `curve25519-dalek` | `5.1.0` | `BSD-3-Clause` | <https://github.com/dalek-cryptography/curve25519-dalek/tree/main/curve25519-dalek> |
| `curve25519-dalek-derive` | `0.1.1` | `MIT/Apache-2.0` | <https://github.com/dalek-cryptography/curve25519-dalek> |
| `darling` | `0.20.11` | `MIT` | <https://github.com/TedDriggs/darling> |
| `darling` | `0.23.0` | `MIT` | <https://github.com/TedDriggs/darling> |
| `darling` | `0.24.1` | `MIT` | <https://github.com/TedDriggs/darling> |
| `darling_core` | `0.20.11` | `MIT` | <https://github.com/TedDriggs/darling> |
| `darling_core` | `0.23.0` | `MIT` | <https://github.com/TedDriggs/darling> |
| `darling_core` | `0.24.1` | `MIT` | <https://github.com/TedDriggs/darling> |
| `darling_macro` | `0.20.11` | `MIT` | <https://github.com/TedDriggs/darling> |
| `darling_macro` | `0.23.0` | `MIT` | <https://github.com/TedDriggs/darling> |
| `darling_macro` | `0.24.1` | `MIT` | <https://github.com/TedDriggs/darling> |
| `data-encoding` | `2.11.0` | `MIT` | <https://github.com/ia0/data-encoding> |
| `der` | `0.7.10` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats/tree/master/der> |
| `der` | `0.8.3` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats> |
| `deranged` | `0.5.9` | `MIT OR Apache-2.0` | <https://github.com/jhpratt/deranged> |
| `derive_builder` | `0.20.2` | `MIT OR Apache-2.0` | <https://github.com/colin-kiegel/rust-derive-builder> |
| `derive_builder_core` | `0.20.2` | `MIT OR Apache-2.0` | <https://github.com/colin-kiegel/rust-derive-builder> |
| `derive_builder_macro` | `0.20.2` | `MIT OR Apache-2.0` | <https://github.com/colin-kiegel/rust-derive-builder> |
| `deunicode` | `1.6.2` | `BSD-3-Clause` | <https://github.com/kornelski/deunicode/> |
| `digest` | `0.10.7` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/traits> |
| `digest` | `0.11.3` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/traits> |
| `displaydoc` | `0.2.7` | `MIT OR Apache-2.0` | <https://github.com/yaahc/displaydoc> |
| `document-features` | `0.2.12` | `MIT OR Apache-2.0` | <https://github.com/slint-ui/document-features> |
| `dyn-clone` | `1.0.20` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/dyn-clone> |
| `ecdsa` | `0.17.1` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/signatures> |
| `ed25519` | `3.0.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/signatures> |
| `ed25519-dalek` | `3.0.0` | `BSD-3-Clause` | <https://github.com/dalek-cryptography/curve25519-dalek/tree/main/ed25519-dalek> |
| `either` | `1.19.0` | `MIT OR Apache-2.0` | <https://github.com/rayon-rs/either> |
| `elliptic-curve` | `0.14.3` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/traits> |
| `email-encoding` | `0.4.4` | `MIT OR Apache-2.0` | <https://github.com/lettre/email-encoding> |
| `email_address` | `0.2.10` | `MIT OR Apache-2.0` | <https://github.com/johnstonskj/rust-email_address.git> |
| `encoding_rs` | `0.8.35` | `(Apache-2.0 OR MIT) AND BSD-3-Clause` | <https://github.com/hsivonen/encoding_rs> |
| `encoding_rs_io` | `0.1.8` | `MIT OR Apache-2.0` | <https://github.com/BurntSushi/encoding_rs_io> |
| `equivalent` | `1.0.2` | `Apache-2.0 OR MIT` | <https://github.com/indexmap-rs/equivalent> |
| `errno` | `0.3.14` | `MIT OR Apache-2.0` | <https://github.com/lambda-fairy/rust-errno> |
| `fallible-iterator` | `0.2.0` | `MIT/Apache-2.0` | <https://github.com/sfackler/rust-fallible-iterator> |
| `fallible-iterator` | `0.3.0` | `MIT/Apache-2.0` | <https://github.com/sfackler/rust-fallible-iterator> |
| `fallible-streaming-iterator` | `0.1.9` | `MIT/Apache-2.0` | <https://github.com/sfackler/fallible-streaming-iterator> |
| `fancy-regex` | `0.21.0` | `MIT` | <https://github.com/fancy-regex/fancy-regex> |
| `fast_chemail` | `0.9.6` | `MPL-2.0` | <https://gitlab.com/fast_chemail/fast_chemail-rs> |
| `fast_image_resize` | `5.5.0` | `MIT OR Apache-2.0` | <https://github.com/cykooz/fast_image_resize> |
| `fastrand` | `2.5.0` | `Apache-2.0 OR MIT` | <https://github.com/smol-rs/fastrand> |
| `fdeflate` | `0.3.7` | `MIT OR Apache-2.0` | <https://github.com/image-rs/fdeflate> |
| `ff` | `0.14.0` | `MIT/Apache-2.0` | <https://github.com/zkcrypto/ff> |
| `fiat-crypto` | `0.3.0` | `MIT OR Apache-2.0 OR BSD-1-Clause` | <https://github.com/mit-plv/fiat-crypto> |
| `find-msvc-tools` | `0.1.9` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/cc-rs> |
| `flate2` | `1.1.11` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/flate2-rs> |
| `fluent-uri` | `0.4.1` | `MIT` | <https://github.com/yescallop/fluent-uri-rs> |
| `fnv` | `1.0.7` | `Apache-2.0 / MIT` | <https://github.com/servo/rust-fnv> |
| `foldhash` | `0.2.0` | `Zlib` | <https://github.com/orlp/foldhash> |
| `form_urlencoded` | `1.2.3` | `MIT OR Apache-2.0` | <https://github.com/servo/rust-url> |
| `futures-channel` | `0.3.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/futures-rs> |
| `futures-core` | `0.3.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/futures-rs> |
| `futures-executor` | `0.3.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/futures-rs> |
| `futures-io` | `0.3.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/futures-rs> |
| `futures-lite` | `2.6.1` | `Apache-2.0 OR MIT` | <https://github.com/smol-rs/futures-lite> |
| `futures-macro` | `0.3.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/futures-rs> |
| `futures-sink` | `0.3.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/futures-rs> |
| `futures-task` | `0.3.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/futures-rs> |
| `futures-util` | `0.3.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/futures-rs> |
| `generic-array` | `0.14.7` | `MIT` | <https://github.com/fizyk20/generic-array.git> |
| `getrandom` | `0.2.17` | `MIT OR Apache-2.0` | <https://github.com/rust-random/getrandom> |
| `getrandom` | `0.3.4` | `MIT OR Apache-2.0` | <https://github.com/rust-random/getrandom> |
| `getrandom` | `0.4.3` | `MIT OR Apache-2.0` | <https://github.com/rust-random/getrandom> |
| `ghash` | `0.5.1` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/universal-hashes> |
| `gif` | `0.14.2` | `MIT OR Apache-2.0` | <https://github.com/image-rs/image-gif> |
| `granit-parser` | `3.1.1` | `MIT OR Apache-2.0` | <https://github.com/bourumir-wyngs/granit-parser> |
| `group` | `0.14.0` | `MIT/Apache-2.0` | <https://github.com/zkcrypto/group> |
| `h2` | `0.4.21` | `MIT` | <https://github.com/hyperium/h2> |
| `handlebars` | `6.4.3` | `MIT` | <https://github.com/sunng87/handlebars-rust> |
| `hashbrown` | `0.12.3` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/hashbrown> |
| `hashbrown` | `0.17.1` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/hashbrown> |
| `hashlink` | `0.12.3` | `MIT OR Apache-2.0` | <https://github.com/djc/hashlink> |
| `heck` | `0.5.0` | `MIT OR Apache-2.0` | <https://github.com/withoutboats/heck> |
| `hermit-abi` | `0.5.2` | `MIT OR Apache-2.0` | <https://github.com/hermit-os/hermit-rs> |
| `hex` | `0.4.3` | `MIT OR Apache-2.0` | <https://github.com/KokaKiwi/rust-hex> |
| `hmac` | `0.12.1` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/MACs> |
| `hmac` | `0.13.0` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/MACs> |
| `hostname` | `0.4.2` | `MIT` | <https://github.com/djc/hostname> |
| `http` | `1.4.2` | `MIT OR Apache-2.0` | <https://github.com/hyperium/http> |
| `http-body` | `1.1.0` | `MIT` | <https://github.com/hyperium/http-body> |
| `http-body-util` | `0.1.4` | `MIT` | <https://github.com/hyperium/http-body> |
| `httparse` | `1.10.1` | `MIT OR Apache-2.0` | <https://github.com/seanmonstar/httparse> |
| `httpdate` | `1.0.3` | `MIT OR Apache-2.0` | <https://github.com/pyfisch/httpdate> |
| `hybrid-array` | `0.4.13` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/hybrid-array> |
| `hyper` | `1.11.0` | `MIT` | <https://github.com/hyperium/hyper> |
| `hyper-rustls` | `0.27.11` | `Apache-2.0 OR ISC OR MIT` | <https://github.com/rustls/hyper-rustls> |
| `hyper-util` | `0.1.20` | `MIT` | <https://github.com/hyperium/hyper-util> |
| `iana-time-zone` | `0.1.65` | `MIT OR Apache-2.0` | <https://github.com/strawlab/iana-time-zone> |
| `iana-time-zone-haiku` | `0.1.2` | `MIT OR Apache-2.0` | <https://github.com/strawlab/iana-time-zone> |
| `icu_collections` | `2.4.0` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `icu_locale_core` | `2.4.0` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `icu_normalizer` | `2.4.0` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `icu_normalizer_data` | `2.4.0` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `icu_properties` | `2.4.0` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `icu_properties_data` | `2.4.0` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `icu_provider` | `2.4.0` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `ident_case` | `1.0.1` | `MIT/Apache-2.0` | <https://github.com/TedDriggs/ident_case> |
| `idna` | `1.1.0` | `MIT OR Apache-2.0` | <https://github.com/servo/rust-url/> |
| `idna_adapter` | `1.2.2` | `Apache-2.0 OR MIT` | <https://github.com/hsivonen/idna_adapter> |
| `image` | `0.25.10` | `MIT OR Apache-2.0` | <https://github.com/image-rs/image> |
| `image-webp` | `0.2.5` | `MIT OR Apache-2.0` | <https://github.com/image-rs/image-webp> |
| `imagesize` | `0.15.0` | `MIT` | <https://github.com/Roughsketch/imagesize> |
| `indexmap` | `1.9.3` | `Apache-2.0 OR MIT` | <https://github.com/bluss/indexmap> |
| `indexmap` | `2.14.0` | `Apache-2.0 OR MIT` | <https://github.com/indexmap-rs/indexmap> |
| `Inflector` | `0.11.4` | `BSD-2-Clause` | <https://github.com/whatisinternet/inflector> |
| `inout` | `0.1.4` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/utils> |
| `ipnet` | `2.12.3` | `MIT OR Apache-2.0` | <https://github.com/krisprice/ipnet> |
| `itertools` | `0.14.0` | `MIT OR Apache-2.0` | <https://github.com/rust-itertools/itertools> |
| `itoa` | `1.0.18` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/itoa> |
| `jiff` | `0.2.46` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jiff` | `1.1.1` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jiff-core` | `0.1.8` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jiff-core` | `1.1.1` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jiff-static` | `0.2.46` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jiff-static` | `1.1.1` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jiff-tzdb` | `0.1.10` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jiff-tzdb` | `1.0.0` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jiff-tzdb-platform` | `0.1.3` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jiff-tzdb-platform` | `1.0.0` | `Unlicense OR MIT` | <https://github.com/BurntSushi/jiff> |
| `jni` | `0.22.5` | `MIT OR Apache-2.0` | <https://github.com/jni-rs/jni-rs> |
| `jni-macros` | `0.22.5` | `MIT OR Apache-2.0` | <https://github.com/jni-rs/jni-rs> |
| `jni-sys` | `0.4.1` | `MIT OR Apache-2.0` | <https://github.com/jni-rs/jni-sys> |
| `jni-sys-macros` | `0.4.1` | `MIT OR Apache-2.0` | <https://github.com/jni-rs/jni-sys> |
| `js-sys` | `0.3.103` | `MIT OR Apache-2.0` | <https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys> |
| `jsonschema` | `0.67.0` | `MIT` | <https://github.com/Stranger6667/jsonschema> |
| `jsonschema-graph` | `0.67.0` | `MIT` | <https://github.com/Stranger6667/jsonschema> |
| `jsonschema-regex` | `0.67.0` | `MIT` | <https://github.com/Stranger6667/jsonschema> |
| `jsonschema-value` | `0.67.0` | `MIT` | <https://github.com/Stranger6667/jsonschema> |
| `lazy_static` | `1.5.1` | `MIT OR Apache-2.0` | <https://github.com/rust-lang-nursery/lazy-static.rs> |
| `lettre` | `0.11.26` | `MIT` | <https://github.com/lettre/lettre> |
| `libc` | `0.2.189` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/libc> |
| `libm` | `0.2.16` | `MIT` | <https://github.com/rust-lang/compiler-builtins> |
| `libredox` | `0.1.18` | `MIT` | <https://gitlab.redox-os.org/redox-os/libredox.git> |
| `libsqlite3-sys` | `0.39.1` | `MIT` | <https://github.com/rusqlite/rusqlite> |
| `linux-raw-sys` | `0.12.1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | <https://github.com/sunfishcode/linux-raw-sys> |
| `litemap` | `0.8.3` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `litrs` | `1.1.0` | `MIT OR Apache-2.0` | <https://github.com/LukasKalbertodt/litrs> |
| `lock_api` | `0.4.14` | `MIT OR Apache-2.0` | <https://github.com/Amanieu/parking_lot> |
| `log` | `0.4.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/log> |
| `matchers` | `0.2.0` | `MIT` | <https://github.com/hawkw/matchers> |
| `matchit` | `0.8.4` | `MIT AND BSD-3-Clause` | <https://github.com/ibraheemdev/matchit> |
| `md-5` | `0.11.0` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/hashes> |
| `memchr` | `2.8.3` | `Unlicense OR MIT` | <https://github.com/BurntSushi/memchr> |
| `memo-map` | `0.3.4` | `Apache-2.0` | <https://github.com/mitsuhiko/memo-map> |
| `micromap` | `0.3.0` | `MIT` | <https://github.com/yegor256/micromap> |
| `mime` | `0.3.17` | `MIT OR Apache-2.0` | <https://github.com/hyperium/mime> |
| `minijinja` | `2.24.0` | `Apache-2.0` | <https://github.com/mitsuhiko/minijinja> |
| `miniz_oxide` | `0.8.9` | `MIT OR Zlib OR Apache-2.0` | <https://github.com/Frommi/miniz_oxide/tree/master/miniz_oxide> |
| `miniz_oxide` | `0.9.1` | `MIT OR Zlib OR Apache-2.0` | <https://github.com/Frommi/miniz_oxide/tree/master/miniz_oxide> |
| `mio` | `1.2.2` | `MIT` | <https://github.com/tokio-rs/mio> |
| `moxcms` | `0.8.2` | `BSD-3-Clause OR Apache-2.0` | <https://github.com/awxkee/moxcms.git> |
| `multer` | `3.1.0` | `MIT` | <https://github.com/rwf2/multer> |
| `murklet` | `0.10.0` | `MIT OR Apache-2.0` | <https://github.com/guttenbergovitz/murklet> |
| `nix` | `0.32.0` | `MIT` | <https://github.com/nix-rust/nix> |
| `nohash-hasher` | `0.2.0` | `Apache-2.0 OR MIT` | <https://github.com/paritytech/nohash-hasher> |
| `nom` | `8.0.0` | `MIT` | <https://github.com/rust-bakery/nom> |
| `nu-ansi-term` | `0.50.3` | `MIT` | <https://github.com/nushell/nu-ansi-term> |
| `num-bigint` | `0.4.8` | `MIT OR Apache-2.0` | <https://github.com/rust-num/num-bigint> |
| `num-bigint-dig` | `0.8.6` | `MIT/Apache-2.0` | <https://github.com/dignifiedquire/num-bigint> |
| `num-conv` | `0.2.2` | `MIT OR Apache-2.0` | <https://github.com/jhpratt/num-conv> |
| `num-integer` | `0.1.47` | `MIT OR Apache-2.0` | <https://github.com/rust-num/num-integer> |
| `num-iter` | `0.1.46` | `MIT OR Apache-2.0` | <https://github.com/rust-num/num-iter> |
| `num-modular` | `0.6.4` | `Apache-2.0` | <https://github.com/cmpute/num-modular> |
| `num-order` | `1.2.0` | `Apache-2.0` | <https://github.com/cmpute/num-order> |
| `num-traits` | `0.2.19` | `MIT OR Apache-2.0` | <https://github.com/rust-num/num-traits> |
| `oauth2` | `5.0.0` | `MIT OR Apache-2.0` | <https://github.com/ramosbugs/oauth2-rs> |
| `objc2-core-foundation` | `0.3.2` | `Zlib OR Apache-2.0 OR MIT` | <https://github.com/madsmtm/objc2> |
| `objc2-system-configuration` | `0.3.2` | `Zlib OR Apache-2.0 OR MIT` | <https://github.com/madsmtm/objc2> |
| `once_cell` | `1.21.4` | `MIT OR Apache-2.0` | <https://github.com/matklad/once_cell> |
| `opaque-debug` | `0.3.1` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/utils> |
| `openidconnect` | `4.1.0` | `MIT` | <https://github.com/ramosbugs/openidconnect-rs> |
| `openssl-probe` | `0.2.2` | `MIT OR Apache-2.0` | <https://github.com/rustls/openssl-probe> |
| `opentelemetry` | `0.33.1` | `Apache-2.0` | <https://github.com/open-telemetry/opentelemetry-rust/tree/main/opentelemetry> |
| `opentelemetry-http` | `0.33.1` | `Apache-2.0` | <https://github.com/open-telemetry/opentelemetry-rust/tree/main/opentelemetry-http> |
| `opentelemetry-otlp` | `0.33.1` | `Apache-2.0` | <https://github.com/open-telemetry/opentelemetry-rust/tree/main/opentelemetry-otlp> |
| `opentelemetry-proto` | `0.33.1` | `Apache-2.0` | <https://github.com/open-telemetry/opentelemetry-rust/tree/main/opentelemetry-proto> |
| `opentelemetry_sdk` | `0.33.1` | `Apache-2.0` | <https://github.com/open-telemetry/opentelemetry-rust/tree/main/opentelemetry-sdk> |
| `ordered-float` | `2.10.1` | `MIT` | <https://github.com/reem/rust-ordered-float> |
| `outref` | `0.5.2` | `MIT` | <https://github.com/Nugine/outref> |
| `p256` | `0.14.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/elliptic-curves> |
| `p384` | `0.14.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/elliptic-curves> |
| `parking` | `2.2.1` | `Apache-2.0 OR MIT` | <https://github.com/smol-rs/parking> |
| `parking_lot` | `0.12.5` | `MIT OR Apache-2.0` | <https://github.com/Amanieu/parking_lot> |
| `parking_lot_core` | `0.9.12` | `MIT OR Apache-2.0` | <https://github.com/Amanieu/parking_lot> |
| `password-hash` | `0.5.0` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/traits/tree/master/password-hash> |
| `pem-rfc7468` | `0.7.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats/tree/master/pem-rfc7468> |
| `pem-rfc7468` | `1.0.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats> |
| `percent-encoding` | `2.3.2` | `MIT OR Apache-2.0` | <https://github.com/servo/rust-url/> |
| `pest` | `2.8.8` | `MIT OR Apache-2.0` | <https://github.com/pest-parser/pest> |
| `pest_derive` | `2.8.8` | `MIT OR Apache-2.0` | <https://github.com/pest-parser/pest> |
| `pest_generator` | `2.8.8` | `MIT OR Apache-2.0` | <https://github.com/pest-parser/pest> |
| `pest_meta` | `2.8.8` | `MIT OR Apache-2.0` | <https://github.com/pest-parser/pest> |
| `phf` | `0.13.1` | `MIT` | <https://github.com/rust-phf/rust-phf> |
| `phf_shared` | `0.13.1` | `MIT` | <https://github.com/rust-phf/rust-phf> |
| `pin-project-lite` | `0.2.19` | `Apache-2.0 OR MIT` | <https://github.com/taiki-e/pin-project-lite> |
| `pkcs1` | `0.7.5` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats/tree/master/pkcs1> |
| `pkcs8` | `0.10.2` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats/tree/master/pkcs8> |
| `pkcs8` | `0.11.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats> |
| `pkg-config` | `0.3.33` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/pkg-config-rs> |
| `png` | `0.18.1` | `MIT OR Apache-2.0` | <https://github.com/image-rs/image-png> |
| `polling` | `3.11.0` | `Apache-2.0 OR MIT` | <https://github.com/smol-rs/polling> |
| `polyval` | `0.6.2` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/universal-hashes> |
| `portable-atomic` | `1.15.0` | `Apache-2.0 OR MIT` | <https://github.com/taiki-e/portable-atomic> |
| `portable-atomic-util` | `0.2.8` | `Apache-2.0 OR MIT` | <https://github.com/taiki-e/portable-atomic-util> |
| `postgres-protocol` | `0.6.12` | `MIT OR Apache-2.0` | <https://github.com/rust-postgres/rust-postgres> |
| `postgres-types` | `0.2.14` | `MIT OR Apache-2.0` | <https://github.com/rust-postgres/rust-postgres> |
| `potential_utf` | `0.1.6` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `powerfmt` | `0.2.1` | `MIT OR Apache-2.0` | <https://github.com/jhpratt/powerfmt> |
| `ppv-lite86` | `0.2.21` | `MIT OR Apache-2.0` | <https://github.com/cryptocorrosion/cryptocorrosion> |
| `primefield` | `0.14.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/elliptic-curves> |
| `primeorder` | `0.14.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/elliptic-curves> |
| `proc-macro-crate` | `3.5.0` | `MIT OR Apache-2.0` | <https://github.com/bkchr/proc-macro-crate> |
| `proc-macro2` | `1.0.107` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/proc-macro2> |
| `prost` | `0.14.6` | `Apache-2.0` | <https://github.com/tokio-rs/prost> |
| `prost-derive` | `0.14.6` | `Apache-2.0` | <https://github.com/tokio-rs/prost> |
| `pxfm` | `0.2.1` | `BSD-3-Clause OR Apache-2.0` | <https://github.com/awxkee/pxfm> |
| `quick-error` | `2.0.1` | `MIT/Apache-2.0` | <http://github.com/tailhook/quick-error> |
| `quote` | `1.0.47` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/quote> |
| `quoted_printable` | `0.5.2` | `0BSD` | <https://github.com/staktrace/quoted-printable> |
| `r-efi` | `5.3.0` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | <https://github.com/r-efi/r-efi> |
| `r-efi` | `6.0.0` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | <https://github.com/r-efi/r-efi> |
| `rand` | `0.10.2` | `MIT OR Apache-2.0` | <https://github.com/rust-random/rand> |
| `rand` | `0.8.8` | `MIT OR Apache-2.0` | <https://github.com/rust-random/rand> |
| `rand` | `0.9.5` | `MIT OR Apache-2.0` | <https://github.com/rust-random/rand> |
| `rand_chacha` | `0.3.1` | `MIT OR Apache-2.0` | <https://github.com/rust-random/rand> |
| `rand_chacha` | `0.9.0` | `MIT OR Apache-2.0` | <https://github.com/rust-random/rand> |
| `rand_core` | `0.10.1` | `MIT OR Apache-2.0` | <https://github.com/rust-random/rand_core> |
| `rand_core` | `0.6.4` | `MIT OR Apache-2.0` | <https://github.com/rust-random/rand> |
| `rand_core` | `0.9.5` | `MIT OR Apache-2.0` | <https://github.com/rust-random/rand> |
| `redox_syscall` | `0.5.18` | `MIT` | <https://gitlab.redox-os.org/redox-os/syscall> |
| `ref-cast` | `1.0.27` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/ref-cast> |
| `ref-cast-impl` | `1.0.27` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/ref-cast> |
| `referencing` | `0.67.0` | `MIT` | <https://github.com/Stranger6667/jsonschema> |
| `regex` | `1.13.2` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/regex> |
| `regex-automata` | `0.4.19` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/regex> |
| `regex-syntax` | `0.8.12` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/regex> |
| `reqwest` | `0.13.5` | `MIT OR Apache-2.0` | <https://github.com/seanmonstar/reqwest> |
| `rfc6979` | `0.6.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/signatures> |
| `ring` | `0.17.14` | `Apache-2.0 AND ISC` | <https://github.com/briansmith/ring> |
| `rsa` | `0.9.10` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/RSA> |
| `rsqlite-vfs` | `0.2.0` | `MIT` | <https://github.com/Spxg/sqlite-wasm-rs> |
| `rusqlite` | `0.41.1` | `MIT` | <https://github.com/rusqlite/rusqlite> |
| `rustc_version` | `0.4.1` | `MIT OR Apache-2.0` | <https://github.com/djc/rustc-version-rs> |
| `rustix` | `1.1.4` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | <https://github.com/bytecodealliance/rustix> |
| `rustls` | `0.23.49` | `Apache-2.0 OR ISC OR MIT` | <https://github.com/rustls/rustls> |
| `rustls-native-certs` | `0.8.5` | `Apache-2.0 OR ISC OR MIT` | <https://github.com/rustls/rustls-native-certs> |
| `rustls-pki-types` | `1.16.0` | `MIT OR Apache-2.0` | <https://github.com/rustls/pki-types> |
| `rustls-platform-verifier` | `0.7.1` | `MIT OR Apache-2.0` | <https://github.com/rustls/rustls-platform-verifier> |
| `rustls-platform-verifier-android` | `0.2.0` | `MIT OR Apache-2.0` | <https://github.com/rustls/rustls-platform-verifier> |
| `rustls-webpki` | `0.103.17` | `ISC` | <https://github.com/rustls/webpki> |
| `rustversion` | `1.0.23` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/rustversion> |
| `ryu` | `1.0.23` | `Apache-2.0 OR BSL-1.0` | <https://github.com/dtolnay/ryu> |
| `schannel` | `0.1.31` | `MIT` | <https://github.com/steffengy/schannel-rs> |
| `schemars` | `0.9.0` | `MIT` | <https://github.com/GREsau/schemars> |
| `schemars` | `1.2.3` | `MIT` | <https://github.com/GREsau/schemars> |
| `scopeguard` | `1.2.0` | `MIT OR Apache-2.0` | <https://github.com/bluss/scopeguard> |
| `sec1` | `0.8.1` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats> |
| `security-framework` | `3.7.0` | `MIT OR Apache-2.0` | <https://github.com/kornelski/rust-security-framework> |
| `security-framework-sys` | `2.17.0` | `MIT OR Apache-2.0` | <https://github.com/kornelski/rust-security-framework> |
| `semver` | `1.0.28` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/semver> |
| `serde` | `1.0.230` | `MIT OR Apache-2.0` | <https://github.com/serde-rs/serde> |
| `serde-saphyr` | `3.1.0` | `MIT OR Apache-2.0` | <https://github.com/bourumir-wyngs/serde-saphyr> |
| `serde-value` | `0.7.0` | `MIT` | <https://github.com/arcnmx/serde-value> |
| `serde_core` | `1.0.230` | `MIT OR Apache-2.0` | <https://github.com/serde-rs/serde> |
| `serde_derive` | `1.0.230` | `MIT OR Apache-2.0` | <https://github.com/serde-rs/serde> |
| `serde_json` | `1.0.157` | `MIT OR Apache-2.0` | <https://github.com/serde-rs/json> |
| `serde_path_to_error` | `0.1.20` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/path-to-error> |
| `serde_plain` | `1.0.2` | `MIT/Apache-2.0` | <https://github.com/mitsuhiko/serde-plain> |
| `serde_spanned` | `0.6.9` | `MIT OR Apache-2.0` | <https://github.com/toml-rs/toml> |
| `serde_urlencoded` | `0.7.1` | `MIT/Apache-2.0` | <https://github.com/nox/serde_urlencoded> |
| `serde_with` | `3.25.0` | `MIT OR Apache-2.0` | <https://github.com/jonasbb/serde_with/> |
| `serde_with_macros` | `3.25.0` | `MIT OR Apache-2.0` | <https://github.com/jonasbb/serde_with/> |
| `serdect` | `0.4.3` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats> |
| `sha1` | `0.10.7` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/hashes> |
| `sha2` | `0.10.9` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/hashes> |
| `sha2` | `0.11.0` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/hashes> |
| `sharded-slab` | `0.1.7` | `MIT` | <https://github.com/hawkw/sharded-slab> |
| `shlex` | `2.0.1` | `MIT OR Apache-2.0` | <https://github.com/comex/rust-shlex> |
| `signal-hook-registry` | `1.4.8` | `MIT OR Apache-2.0` | <https://github.com/vorner/signal-hook> |
| `signature` | `2.2.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/traits/tree/master/signature> |
| `signature` | `3.0.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/traits> |
| `simd-adler32` | `0.3.10` | `MIT` | <https://github.com/mcountryman/simd-adler32> |
| `simd_cesu8` | `1.2.1` | `Apache-2.0 OR MIT` | <https://github.com/seancroach/simd_cesu8> |
| `simdutf8` | `0.1.5` | `MIT OR Apache-2.0` | <https://github.com/rusticstuff/simdutf8> |
| `siphasher` | `1.0.3` | `MIT/Apache-2.0` | <https://github.com/jedisct1/rust-siphash> |
| `slab` | `0.4.12` | `MIT` | <https://github.com/tokio-rs/slab> |
| `smallvec` | `1.15.2` | `MIT OR Apache-2.0` | <https://github.com/servo/rust-smallvec> |
| `socket2` | `0.6.5` | `MIT OR Apache-2.0` | <https://github.com/rust-lang/socket2> |
| `spin` | `0.9.9` | `MIT` | <https://github.com/mvdnes/spin-rs.git> |
| `spki` | `0.7.3` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats/tree/master/spki> |
| `spki` | `0.8.1` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/formats> |
| `sqlite-wasm-rs` | `0.6.3` | `MIT` | <https://github.com/Spxg/sqlite-wasm-rs> |
| `stable_deref_trait` | `1.2.1` | `MIT OR Apache-2.0` | <https://github.com/storyyeller/stable_deref_trait> |
| `static_assertions_next` | `1.1.2` | `MIT OR Apache-2.0` | <https://github.com/scuffletv/static-assertions> |
| `stringprep` | `0.1.5` | `MIT/Apache-2.0` | <https://github.com/sfackler/rust-stringprep> |
| `strsim` | `0.11.1` | `MIT` | <https://github.com/rapidfuzz/strsim-rs> |
| `strum` | `0.27.2` | `MIT` | <https://github.com/Peternator7/strum> |
| `strum` | `0.28.0` | `MIT` | <https://github.com/Peternator7/strum> |
| `strum_macros` | `0.27.2` | `MIT` | <https://github.com/Peternator7/strum> |
| `strum_macros` | `0.28.0` | `MIT` | <https://github.com/Peternator7/strum> |
| `subtle` | `2.6.1` | `BSD-3-Clause` | <https://github.com/dalek-cryptography/subtle> |
| `syn` | `2.0.119` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/syn> |
| `syn` | `3.0.3` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/syn> |
| `sync_wrapper` | `1.0.2` | `Apache-2.0` | <https://github.com/Actyx/sync_wrapper> |
| `synstructure` | `0.14.0` | `MIT` | <https://github.com/mystor/synstructure> |
| `tempfile` | `3.27.0` | `MIT OR Apache-2.0` | <https://github.com/Stebalien/tempfile> |
| `thiserror` | `1.0.69` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/thiserror> |
| `thiserror` | `2.0.21` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/thiserror> |
| `thiserror-impl` | `1.0.69` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/thiserror> |
| `thiserror-impl` | `2.0.21` | `MIT OR Apache-2.0` | <https://github.com/dtolnay/thiserror> |
| `thread_local` | `1.1.10` | `MIT OR Apache-2.0` | <https://github.com/Amanieu/thread_local-rs> |
| `time` | `0.3.55` | `MIT OR Apache-2.0` | <https://github.com/time-rs/time> |
| `time-core` | `0.1.9` | `MIT OR Apache-2.0` | <https://github.com/time-rs/time> |
| `time-macros` | `0.2.32` | `MIT OR Apache-2.0` | <https://github.com/time-rs/time> |
| `tinystr` | `0.8.5` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `tinyvec` | `1.12.0` | `Zlib OR Apache-2.0 OR MIT` | <https://github.com/Lokathor/tinyvec> |
| `tinyvec_macros` | `0.1.1` | `MIT OR Apache-2.0 OR Zlib` | <https://github.com/Soveu/tinyvec_macros> |
| `tokio` | `1.54.2` | `MIT` | <https://github.com/tokio-rs/tokio> |
| `tokio-macros` | `2.7.1` | `MIT` | <https://github.com/tokio-rs/tokio> |
| `tokio-postgres` | `0.7.18` | `MIT OR Apache-2.0` | <https://github.com/rust-postgres/rust-postgres> |
| `tokio-rustls` | `0.26.6` | `MIT OR Apache-2.0` | <https://github.com/rustls/tokio-rustls> |
| `tokio-stream` | `0.1.19` | `MIT` | <https://github.com/tokio-rs/tokio> |
| `tokio-tungstenite` | `0.29.0` | `MIT` | <https://github.com/snapview/tokio-tungstenite> |
| `tokio-util` | `0.7.19` | `MIT` | <https://github.com/tokio-rs/tokio> |
| `toml` | `0.8.23` | `MIT OR Apache-2.0` | <https://github.com/toml-rs/toml> |
| `toml_datetime` | `0.6.11` | `MIT OR Apache-2.0` | <https://github.com/toml-rs/toml> |
| `toml_datetime` | `1.1.1+spec-1.1.0` | `MIT OR Apache-2.0` | <https://github.com/toml-rs/toml> |
| `toml_edit` | `0.22.27` | `MIT OR Apache-2.0` | <https://github.com/toml-rs/toml> |
| `toml_edit` | `0.25.13+spec-1.1.0` | `MIT OR Apache-2.0` | <https://github.com/toml-rs/toml> |
| `toml_parser` | `1.1.2+spec-1.1.0` | `MIT OR Apache-2.0` | <https://github.com/toml-rs/toml> |
| `toml_write` | `0.1.2` | `MIT OR Apache-2.0` | <https://github.com/toml-rs/toml> |
| `tower` | `0.5.3` | `MIT` | <https://github.com/tower-rs/tower> |
| `tower-http` | `0.6.11` | `MIT` | <https://github.com/tower-rs/tower-http> |
| `tower-layer` | `0.3.3` | `MIT` | <https://github.com/tower-rs/tower> |
| `tower-service` | `0.3.3` | `MIT` | <https://github.com/tower-rs/tower> |
| `tracing` | `0.1.44` | `MIT` | <https://github.com/tokio-rs/tracing> |
| `tracing-attributes` | `0.1.31` | `MIT` | <https://github.com/tokio-rs/tracing> |
| `tracing-core` | `0.1.36` | `MIT` | <https://github.com/tokio-rs/tracing> |
| `tracing-opentelemetry` | `0.34.0` | `MIT` | <https://github.com/tokio-rs/tracing-opentelemetry> |
| `tracing-serde` | `0.2.1` | `MIT` | <https://github.com/tokio-rs/tracing> |
| `tracing-subscriber` | `0.3.24` | `MIT` | <https://github.com/tokio-rs/tracing> |
| `try-lock` | `0.2.5` | `MIT` | <https://github.com/seanmonstar/try-lock> |
| `tungstenite` | `0.29.0` | `MIT OR Apache-2.0` | <https://github.com/snapview/tungstenite-rs> |
| `typed-path` | `0.13.0` | `MIT OR Apache-2.0` | <https://github.com/chipsenkbeil/typed-path> |
| `typenum` | `1.20.1` | `MIT OR Apache-2.0` | <https://github.com/paholg/typenum> |
| `ucd-trie` | `0.1.7` | `MIT OR Apache-2.0` | <https://github.com/BurntSushi/ucd-generate> |
| `unicode-bidi` | `0.3.18` | `MIT OR Apache-2.0` | <https://github.com/servo/unicode-bidi> |
| `unicode-general-category` | `1.1.0` | `Apache-2.0` | <https://github.com/yeslogic/unicode-general-category> |
| `unicode-ident` | `1.0.24` | `(MIT OR Apache-2.0) AND Unicode-3.0` | <https://github.com/dtolnay/unicode-ident> |
| `unicode-normalization` | `0.1.25` | `MIT OR Apache-2.0` | <https://github.com/unicode-rs/unicode-normalization> |
| `unicode-properties` | `0.1.4` | `MIT/Apache-2.0` | <https://github.com/unicode-rs/unicode-properties> |
| `unicode-width` | `0.2.3` | `MIT OR Apache-2.0` | <https://github.com/unicode-rs/unicode-width> |
| `universal-hash` | `0.5.1` | `MIT OR Apache-2.0` | <https://github.com/RustCrypto/traits> |
| `untrusted` | `0.9.0` | `ISC` | <https://github.com/briansmith/untrusted> |
| `ureq` | `2.12.1` | `MIT OR Apache-2.0` | <https://github.com/algesten/ureq> |
| `ureq` | `3.6.0` | `MIT OR Apache-2.0` | <https://github.com/algesten/ureq> |
| `ureq-proto` | `0.7.2` | `MIT OR Apache-2.0` | <https://github.com/algesten/ureq-proto> |
| `url` | `2.5.9` | `MIT OR Apache-2.0` | <https://github.com/servo/rust-url> |
| `utf8-zero` | `0.8.1` | `MIT OR Apache-2.0` | <https://github.com/algesten/utf8-zero> |
| `utf8_iter` | `1.1.0` | `Apache-2.0 OR MIT` | <https://github.com/hsivonen/utf8_iter> |
| `utf_types` | `1.0.0` | `Apache-2.0 OR MIT` | <https://github.com/hsivonen/utf_types> |
| `uuid-simd` | `0.8.0` | `MIT` | <https://github.com/Nugine/simd> |
| `valuable` | `0.1.1` | `MIT` | <https://github.com/tokio-rs/valuable> |
| `vcpkg` | `0.2.15` | `MIT/Apache-2.0` | <https://github.com/mcgoo/vcpkg-rs> |
| `version_check` | `0.9.5` | `MIT/Apache-2.0` | <https://github.com/SergioBenitez/version_check> |
| `vsimd` | `0.8.0` | `MIT` | <https://github.com/Nugine/simd> |
| `want` | `0.3.2` | `MIT` | <https://github.com/seanmonstar/want> |
| `wasi` | `0.11.1+wasi-snapshot-preview1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | <https://github.com/bytecodealliance/wasi> |
| `wasi` | `0.14.7+wasi-0.2.4` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | <https://github.com/bytecodealliance/wasi-rs> |
| `wasip2` | `1.0.4+wasi-0.2.12` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | <https://github.com/bytecodealliance/wasi-rs> |
| `wasite` | `1.0.2` | `Apache-2.0 OR BSL-1.0 OR MIT` | <https://github.com/ardaku/wasite> |
| `wasm-bindgen` | `0.2.126` | `MIT OR Apache-2.0` | <https://github.com/wasm-bindgen/wasm-bindgen> |
| `wasm-bindgen-futures` | `0.4.76` | `MIT OR Apache-2.0` | <https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/futures> |
| `wasm-bindgen-macro` | `0.2.126` | `MIT OR Apache-2.0` | <https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/macro> |
| `wasm-bindgen-macro-support` | `0.2.126` | `MIT OR Apache-2.0` | <https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/macro-support> |
| `wasm-bindgen-shared` | `0.2.126` | `MIT OR Apache-2.0` | <https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/shared> |
| `web-sys` | `0.3.103` | `MIT OR Apache-2.0` | <https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/web-sys> |
| `web-time` | `1.1.0` | `MIT OR Apache-2.0` | <https://github.com/daxpedda/web-time> |
| `webpki-root-certs` | `1.0.12` | `CDLA-Permissive-2.0` | <https://github.com/rustls/webpki-roots> |
| `webpki-roots` | `0.26.11` | `CDLA-Permissive-2.0` | <https://github.com/rustls/webpki-roots> |
| `webpki-roots` | `1.0.12` | `CDLA-Permissive-2.0` | <https://github.com/rustls/webpki-roots> |
| `weezl` | `0.1.12` | `MIT OR Apache-2.0` | <https://github.com/image-rs/weezl> |
| `whoami` | `2.1.2` | `Apache-2.0 OR BSL-1.0 OR MIT` | <https://github.com/ardaku/whoami> |
| `windows-core` | `0.62.2` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows-implement` | `0.60.2` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows-interface` | `0.59.3` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows-link` | `0.100.0` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows-link` | `0.2.1` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows-result` | `0.4.1` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows-strings` | `0.5.1` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows-sys` | `0.52.0` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows-sys` | `0.61.2` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows-targets` | `0.52.6` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows_aarch64_gnullvm` | `0.52.6` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows_aarch64_msvc` | `0.52.6` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows_i686_gnu` | `0.52.6` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows_i686_gnullvm` | `0.52.6` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows_i686_msvc` | `0.52.6` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows_x86_64_gnu` | `0.52.6` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows_x86_64_gnullvm` | `0.52.6` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `windows_x86_64_msvc` | `0.52.6` | `MIT OR Apache-2.0` | <https://github.com/microsoft/windows-rs> |
| `winnow` | `0.7.15` | `MIT` | <https://github.com/winnow-rs/winnow> |
| `winnow` | `1.0.4` | `MIT` | <https://github.com/winnow-rs/winnow> |
| `wit-bindgen` | `0.57.1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | <https://github.com/bytecodealliance/wit-bindgen> |
| `wnaf` | `0.14.1` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/elliptic-curves> |
| `writeable` | `0.6.4` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `yoke` | `0.8.4` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `yoke-derive` | `0.8.4` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `zerocopy` | `0.8.55` | `BSD-2-Clause OR Apache-2.0 OR MIT` | <https://github.com/google/zerocopy> |
| `zerocopy-derive` | `0.8.55` | `BSD-2-Clause OR Apache-2.0 OR MIT` | <https://github.com/google/zerocopy> |
| `zerofrom` | `0.1.8` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `zerofrom-derive` | `0.1.8` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `zeroize` | `1.9.2` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/utils> |
| `zeroize_derive` | `1.5.0` | `Apache-2.0 OR MIT` | <https://github.com/RustCrypto/utils> |
| `zerotrie` | `0.2.5` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `zerovec` | `0.11.9` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `zerovec-derive` | `0.11.7` | `Unicode-3.0` | <https://github.com/unicode-org/icu4x> |
| `zip` | `9.9.0` | `MIT` | <https://github.com/zip-rs/zip2> |
| `zlib-rs` | `0.6.9` | `Zlib` | <https://github.com/trifectatechfoundation/zlib-rs> |
| `zmij` | `1.0.23` | `MIT` | <https://github.com/dtolnay/zmij> |
| `zune-core` | `0.5.4` | `MIT OR Apache-2.0 OR Zlib` | <https://github.com/etemesi254/zune-image> |
| `zune-jpeg` | `0.5.15` | `MIT OR Apache-2.0 OR Zlib` | <https://github.com/etemesi254/zune-image/tree/dev/crates/zune-jpeg> |
