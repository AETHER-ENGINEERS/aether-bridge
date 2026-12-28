# Third-party code

Outside libraries this project depends on, each under its own licence. Each one's notice is kept here (and in its crate)
when the dependency is added. None is vendored or copied into our sources.

| Library | Licence | Used for | Added |
|---|---|---|---|
| [str0m](https://github.com/algesten/str0m) | MIT OR Apache-2.0 | ICE-lite, DTLS, SCTP and data channels for NetherNet | 2026-12-27 |
| [str0m-rust-crypto](https://github.com/algesten/str0m) | MIT OR Apache-2.0 | str0m's pure-Rust crypto backend | 2026-12-27 |
| [aes](https://github.com/RustCrypto/block-ciphers), [hmac](https://github.com/RustCrypto/MACs), [sha2](https://github.com/RustCrypto/hashes) | MIT OR Apache-2.0 | LAN discovery sealing | 2026-12-27 |
| [flate2](https://github.com/rust-lang/flate2-rs) | MIT OR Apache-2.0 | batch compression | 2026-12-27 |
| [serde_json](https://github.com/serde-rs/json) | MIT OR Apache-2.0 | schema-driven packet values | 2026-12-27 |
| [socket2](https://github.com/rust-lang/socket2) | MIT OR Apache-2.0 | the shared discovery socket | 2026-12-27 |
| [rand](https://github.com/rust-random/rand) | MIT OR Apache-2.0 | network IDs and nonces | 2026-12-27 |
| [base64](https://github.com/marshallpierce/rust-base64) | MIT OR Apache-2.0 | reading login tokens | 2026-12-27 |
| [rsa](https://github.com/RustCrypto/RSA), [p384](https://github.com/RustCrypto/elliptic-curves) | MIT OR Apache-2.0 | verifying Xbox Live sign-ins | 2026-12-28 |
| [ureq](https://github.com/algesten/ureq) | MIT OR Apache-2.0 | fetching the sign-in keys | 2026-12-28 |

| [Gradle wrapper](https://github.com/gradle/gradle) | Apache-2.0 | building the companion (`companion/gradle/wrapper`) | 2026-12-28 |

The companion compiles against NeoForge (LGPL-2.1) and uses its Mixin (MIT); both come from the server at runtime and
aren't shipped in the jar.

Their own dependencies come through Cargo with their licences in `Cargo.lock`'s crates. Planned: snap for snappy batches.

**Not included:** Mojang's data: the Java packet report (made by the server jar), Bedrock's block metadata
(Mojang/bedrock-samples) and the protocol schemas (Mojang/bedrock-protocol-docs, "(c) Mojang AB. All rights reserved", under the
Minecraft EULA). The bridge reads a copy you download yourself; see the README.
