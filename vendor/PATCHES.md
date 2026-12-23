# Vendored crates

## mongodb 3.11.0

The official driver, unchanged except for one thing: since 3.9 it refuses servers older than
MongoDB 4.4 (wire version 9), and many companies still run 4.0 or 4.2. The minimum is lowered to
wire version 6 (MongoDB 3.6) in `src/sdam/description/server.rs`, where the patch is marked with a
`ThunderDB:` comment. The driver still speaks the same protocol (OP_MSG, available since 3.6); the
tests in `crates/mongo` use the first release of 3.6, 4.0, 4.2 and 4.4 to check that it works.

Second change, in `src/client/auth/scram.rs` (also marked `ThunderDB:`): servers before 4.4 ignore
`skipEmptyExchange` and only finish a SCRAM login after one more `saslContinue` with an empty
payload. The driver gave up with "expected SCRAM authentication to have completed"; now it sends
that round. A MongoDB 4.0 with a password is in `dev/compose.yaml` for the tests.

Third change, in `src/operation/get_more.rs` (also marked): `getMore` only takes a `comment` since
4.4. The driver copied there the one of the query, so on older servers any result longer than its
first batch (101 documents) failed with "Unrecognized field 'comment'".

To update the driver: copy the new version from the cargo registry over `vendor/mongodb`, delete
`Cargo.lock` and `Cargo.toml.orig`, apply the same changes again and update the version here and in
the root `Cargo.toml`.
