# Vendored crates

## mongodb 3.11.0

The official driver, unchanged except for one thing: since 3.9 it refuses servers older than
MongoDB 4.4 (wire version 9), and many companies still run 4.0 or 4.2. The minimum is lowered to
wire version 6 (MongoDB 3.6) in `src/sdam/description/server.rs`, where the patch is marked with a
`ThunderDB:` comment. The driver still speaks the same protocol (OP_MSG, available since 3.6); the
tests in `crates/mongo` open a MongoDB 4.0 server to check that it works.

To update the driver: copy the new version from the cargo registry over `vendor/mongodb`, delete
`Cargo.lock` and `Cargo.toml.orig`, apply the same change again and update the version here and in
the root `Cargo.toml`.
