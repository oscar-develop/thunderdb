# Contributing to ThunderDB

Thanks for helping. Bug reports, ideas and pull requests are all welcome.

- **Bugs and ideas:** open an [issue](https://github.com/oscar-develop/thunderdb/issues/new/choose). For a bug, say which
  database and version, your operating system, and what you did; a screenshot helps.
- **Security problems:** please don't open a public issue. See [SECURITY.md](SECURITY.md).
- **Pull requests:** for anything bigger than a small fix, open an issue first so we can agree on the approach.
  Keep each pull request to one change.

The main requirement of ThunderDB is speed: nothing may block the window, and a million keys or rows must still scroll
at 60 fps. Changes that touch tables, lists, trees or the messaging between the window and the workers should say how
they were measured.

## Building

See [Build from source](README.md#build-from-source) in the README.

Command-line options for development:

| Option | What it does |
|---|---|
| `--config-dir <folder>` | Use another settings folder |
| `--gallery` | Open the component gallery with a million synthetic rows |
| `--scene <name>` | Open the gallery on one scene: Table, List, Tree, Value, Editor or Console |
| `--bench` | Measure the cost of each frame and exit |
| `--screenshot <png>` | Save a screenshot and exit. Accepts `--click x,y`, `--double-click x,y`, `--right-click x,y`, `--drag x,y,x,y`, `--type text`, `--enter`, `--key ctrl+enter` and `--wait` before it, and `--window 1580x980` to set the window size |

## Checks

Every pull request must pass these (the CI runs them on Windows and Linux; on macOS, only for a release):

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`unwrap`, `expect` and `panic!` are clippy errors outside tests, and `unsafe` is forbidden.

Benchmarks and the real system keyring:

```powershell
cargo test -p thunderdb-core -- --ignored   # uses the real keyring
cargo bench -p thunderdb-core
cargo bench -p thunderdb-redis --bench keys
cargo bench -p thunderdb-postgres --bench rows
```

## Tests against real servers

The normal tests need nothing. The integration tests use the servers in `dev/compose.yaml` (Redis 8, Redis 6, Valkey,
Redis with TLS, PostgreSQL 17 with SSL, two MongoDB 8 and the first releases of 3.6, 4.0, 4.2 and 4.4), which only listen on this computer, on ports 6390 to 6393,
5440, 27040, 27041, 27042 and 27043, and keep nothing when stopped. The passwords in that file are for these local test servers only.

```powershell
docker compose -f dev/compose.yaml up -d
cargo test -p thunderdb-redis --test server -- --ignored --skip tls_with
cargo test -p thunderdb-postgres --test server -- --ignored --skip verify_full
cargo test -p thunderdb-mongo --test server -- --ignored
cargo test -p thunderdb -- --ignored --skip timing
```

The TLS tests need to trust the test certificate authority, which `dev/tls` creates:

```powershell
$env:SSL_CERT_FILE = "$PWD/dev/tls/ca.crt"
cargo test -p thunderdb-redis --test server -- --ignored tls_with
cargo test -p thunderdb-postgres --test server -- --ignored verify_full
Remove-Item Env:SSL_CERT_FILE
```

Test data with volume:

```powershell
cargo run --release -p thunderdb-redis --example seed
Get-Content dev/seed-postgres.sql | docker exec -i thunderdb-dev-postgres-1 psql -U postgres -v ON_ERROR_STOP=1
```

The first creates 1,000,000 keys of every type under `seed:` in database 15 of the Redis on port 6390. The second creates the
`pruebas` database with four schemas, more than 400 tables and `registros.eventos`, with 5,000,000 rows.

## Adding a database

1. **A logic crate** in `crates/<name>`, without egui. It implements `thunderdb_core::Module`: id, name, icon (strokes on a
   24×24 grid), connection type, `ProfileSchema` and summary. The connection form is generated from the schema; `Secret`
   fields go to the keyring.
2. **A view** in `app/src/modules/<name>`. It implements `ModuleUi` (opens connections) and `ConnectionView` (reads events
   and draws). It talks to the logic through `thunderdb_core::link`.
3. **Register it** with one line in `app/src/registry.rs`, and declare the crate in `Cargo.toml` (root and `app`) and the view
   in `app/src/modules/mod.rs`. The core doesn't change.

`app/src/modules/gallery.rs` is a small, complete example of the pattern.

## Translations

Every text in the interface carries Spanish, Catalan and English together (`app/src/i18n.rs` and the `Text::new` calls in
the crates); it doesn't compile if one is missing. Corrections to the English are very welcome.

## Conventions

Code and identifiers are in English. Internal comments and commit messages are mostly in Spanish, the maintainer's
language; you can write yours in English.

## Releases

Maintainers only: bump `version` in the root `Cargo.toml`, commit, and push a tag `vX.Y.Z`. The
[release workflow](.github/workflows/release.yml) builds x64 and ARM64, packages the installer, MSI and ZIP, computes the
SHA-256 and creates a **draft** release from [`.github/release-notes.md`](.github/release-notes.md). Fill in "What's new",
check the files and publish it. Then follow [docs/ANTIVIRUS.md](docs/ANTIVIRUS.md#for-maintainers-after-each-release).

By contributing, you agree that your contributions are licensed under MIT OR Apache-2.0, like the rest of ThunderDB.
