<p align="center">
  <img alt="ThunderDB logo: a database with a lightning bolt" src="docs/readme/icon.png" width="112">
</p>

<h1 align="center">ThunderDB</h1>

<p align="center">
  <b>A native database client that doesn't freeze on big data.</b><br>
  Redis, PostgreSQL and MongoDB in one small app. Millions of keys or rows, still 60 fps.<br>
  Written from scratch in Rust. No browser inside, no account, no telemetry.
</p>

<table align="center">
  <tr>
    <td align="center" width="25%"><h3>0.2 s</h3>from launch to a usable window<br><sub>about 70 MB of memory at rest</sub></td>
    <td align="center" width="25%"><h3>6 ms</h3>to the first Redis keys<br><sub>1,000,000 keys scanned in 1.3 s</sub></td>
    <td align="center" width="25%"><h3>6.5 ms</h3>to the first rows of a 5,000,000-row table<br><sub>PostgreSQL 17</sub></td>
    <td align="center" width="25%"><h3>1.1 ms</h3>CPU per frame on a 1,000,000-row table<br><sub>60 fps needs 16.6 ms</sub></td>
  </tr>
</table>

<p align="center">
  <a href="https://github.com/oscar-develop/thunderdb/releases/latest"><img alt="Latest version" src="https://img.shields.io/github/v/release/oscar-develop/thunderdb?label=download&labelColor=232326&color=FFC107"></a>
  <img alt="Windows, Linux and macOS, x64 and ARM64" src="https://img.shields.io/badge/Windows_%7C_Linux_%7C_macOS-x64_%7C_ARM64-3d3d44?labelColor=232326">
  <a href="https://github.com/oscar-develop/thunderdb/releases/latest"><img alt="Every release is scanned on VirusTotal: the reports are linked at the end of its notes" src="https://img.shields.io/badge/VirusTotal-every_release_scanned-3d3d44?labelColor=232326"></a>
  <a href="#license"><img alt="MIT or Apache-2.0 license" src="https://img.shields.io/badge/license-MIT_or_Apache--2.0-3d3d44?labelColor=232326"></a>
</p>

<p align="center">
  <a href="https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-Setup-x64.exe"><img alt="Download for Windows" src="https://img.shields.io/badge/Download_for_Windows-FFC107?style=for-the-badge&logo=windows11&logoColor=black"></a>
  <a href="#download"><img alt="Linux, macOS and the other Windows formats" src="https://img.shields.io/badge/Linux_%C2%B7_macOS_%C2%B7_More-232326?style=for-the-badge"></a>
  <br>
  <a href="https://thundercode.es/thunderdb"><img alt="Website" src="https://img.shields.io/badge/thundercode.es%2Fthunderdb-232326?style=flat-square&logo=googlechrome&logoColor=white"></a>
  <br>
  <sub>Made by one person. If ThunderDB becomes your everyday database client, please consider supporting it: a star, a bug report or a word to a friend helps.</sub>
</p>

> [!WARNING]
> **Microsoft Defender SmartScreen, Chrome and some antivirus programs may warn about the download or flag it. This is a false positive.**
> ThunderDB is new and its executable is not code-signed yet, so Windows has no reputation for it: SmartScreen shows
> "Windows protected your PC" and some engines guess from heuristics alone. Every file is built by GitHub Actions from this
> repository, never on a personal computer, and false positives are reported to Microsoft as they appear. The details, and what
> you can check yourself, are in [docs/ANTIVIRUS.md](docs/ANTIVIRUS.md).

> [!IMPORTANT]
> **Get ThunderDB only from this repository's [Releases](https://github.com/oscar-develop/thunderdb/releases) or from
> [thundercode.es/thunderdb](https://thundercode.es/thunderdb) (which links here).** Other websites and copies of this repository
> under other accounts are not mine. Nobody from ThunderDB will ever ask you to paste a command into PowerShell or the Run box to
> install or fix it: a comment or message that does is malware. GitHub shows each release file's SHA-256 next to it, and every
> release's notes end with the SHA-256 and the VirusTotal scan of each file.

<table>
  <tr>
    <td width="33%" valign="top">
      <b>Never waits on the server</b><br>
      Every query, scan and export runs off the window's thread. A slow server, a million keys or a
      five-million-row table can't freeze it, and you can cancel anything.
    </td>
    <td width="33%" valign="top">
      <b>Three databases, one app</b><br>
      Redis (and Valkey), PostgreSQL and MongoDB, each with an explorer, a console or SQL editor,
      editing and export. More modules can be added without touching the core.
    </td>
    <td width="33%" valign="top">
      <b>Careful with your data</b><br>
      Read-only connections, a confirmation before anything destructive, edits that never overwrite
      someone else's change, and passwords kept in the system keyring.
    </td>
  </tr>
</table>

<img alt="ThunderDB with a PostgreSQL connection: the schema explorer on the left, an SQL tab with a formatted query and 1,000 result rows with their column types" src="docs/readme/thunderdb-postgres.png" width="100%">

<sub>The interface is in English, Spanish and Catalan. It starts in your system language; you can change it in Settings.</sub>

## How fast

Measured on one Windows 11 PC with the servers in local Docker containers, release build. Frame costs are CPU time
without the GPU; 60 fps leaves 16.6 ms per frame.

| | |
|---|--:|
| Launch to the first frame | 0.21–0.27 s |
| Redis: first keys after a scan starts / 1,000,000 keys scanned | 6 ms / 1.3 s |
| Redis: open a 100 MB string (first MB) / a hash with 1,000,000 fields | 16 ms / 15 ms |
| Redis: Pub/Sub at 10,000 messages per second | none lost |
| PostgreSQL: `SELECT *` on 5,000,000 rows, first rows | 6.5 ms |
| PostgreSQL: export 1,000,000 rows × 14 columns to CSV | 2.2 s |
| PostgreSQL: colour and split a 150 KB SQL script | 0.44 ms |
| MongoDB: first page of 100 documents / page in the middle of 200,000 | 1.3 ms / 14 ms |
| Table with 1,000,000 rows × 30 columns, per frame (mean / p99) | 1.1 / 1.5 ms |
| Tree with 1,010,010 expanded nodes, per frame (mean / p99) | 0.4 / 0.6 ms |

<details>
<summary><b>How it stays fast</b></summary>

- **The window never waits.** It sends work to background tasks and reads their answers with a budget of 4 ms per
  frame. If the window falls behind, reading from the network slows down instead of filling the memory.
- **Its own scrolling.** egui's scroll area loses precision past about 760,000 rows, so tables, lists and trees use their own,
  and only draw what is on screen.
- **Redis keys stored once,** in compact sorted blocks. A tree branch is a slice of the sorted list, so the tree itself
  is never stored, and sorting, filtering and grouping happen off the window's thread.
- **PostgreSQL reads with cursors.** Large results arrive 1,000 rows at a time, and "Load more" continues the same cursor
  instead of running the query again.
- **JSON is never rebuilt.** It is indented from the original text, so big numbers keep every digit and repeated keys
  stay visible.

</details>

## What it does

<table>
  <tr>
    <td width="50%" valign="top">
      <img alt="ThunderDB's Redis key explorer on a database with 1,000,006 keys, filtered on the server to the 12,500 hashes whose name contains usuarios:es, with one of them open" src="docs/readme/thunderdb-redis.png" width="100%">
    </td>
    <td width="50%" valign="top">
      <img alt="ThunderDB showing a MongoDB collection filtered with three conditions chosen from lists (city, age and active), 48 matching documents drawn as trees, and the Aggregation, Schema, Indexes and Validation tabs" src="docs/readme/thunderdb-mongo.png" width="100%">
    </td>
  </tr>
</table>

**Redis and Valkey.** A key explorer as a list or a tree by prefix. Keys are searched on the server by name (starts with,
contains, ends with or is), type and expiry, or with a pattern written by hand, and an instant fuzzy filter narrows the
keys already loaded. Every type opens in a detail panel (strings, hashes, lists, sets, sorted sets
and streams), with formatted JSON. Create, edit, rename, delete and change the expiry of keys, or delete a whole branch.
A console with history, cancel and timeouts that completes about 200 commands and subcommands as you type and shows
each one's syntax. A server view with all of `INFO`, a memory analysis that scans the whole database in the background
and lists the biggest keys with memory by type and by prefix (click a key to open it), and the slow log. Pub/Sub with
patterns. TLS and ACL users.

**PostgreSQL.** A lazy schema explorer (databases, schemas, tables, views, materialized views, functions, sequences, types,
and each table's columns, indexes, keys, constraints, triggers and size), with the DDL of any table, view, sequence,
function, index or trigger one click away: double-click a table to see its data, or right-click it to view its DDL,
copy its name or insert it in the query. SQL tabs with highlighting, autocomplete of tables, columns, keywords and
functions, automatic closing of brackets and quotes, a Format button (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd>),
history and pinned queries, running the statement under the cursor, the selection or everything, and transactions with
autocommit on or off. `EXPLAIN` and `EXPLAIN ANALYZE` drawn as a tree with the slowest step highlighted. A data tab per
table with paging, a visual filter or a `WHERE` written by hand, a search across its text columns, sorting and hidden
columns from the headers, and, with a primary key, editing. Streaming export to CSV, JSON or `INSERT` statements.
The four SSL modes.

**MongoDB.** An explorer with databases, collections, views, time series and indexes. Find with a visual or a JSON filter,
projection, sort, collation, index hint, time limit, skip and limit, with autocomplete of field names and operators,
history and pinned searches. Documents as a
table, as JSON or as an expandable tree, each with buttons to edit, copy, clone or delete it. An aggregation editor with a
menu of stages and saved pipelines. A Schema tab that samples the collection and shows each field's types, an Indexes tab that
shows each index's size and usage and creates or drops them, and a Validation tab to edit the rules or generate a
`$jsonSchema` from the sample. Insert, replace and delete; exact counts;
export to JSON; and a `runCommand` console with history. `mongodb://` and `mongodb+srv://` connection strings.
Works with servers as old as MongoDB 3.6.

**Filters without writing queries.** In all three, a filter can be built by choosing instead of writing:
`[field] [operator] [value]` conditions for PostgreSQL tables and MongoDB collections, joined by all or any of them,
with the operators that fit each type (text, numbers, dates, booleans, null or missing, lists); and the name, type and
expiry of Redis keys. The filter becomes ordinary SQL, a MongoDB filter or a `SCAN` pattern, and "Write SQL",
"Write query" or "Write pattern" shows it to change by hand. Text is matched as typed: `%`, `_`, `.` or `*` are not
wildcards. The rows or documents that match are counted by themselves, the last filter of each table and collection
is remembered, and a right click on a cell filters by its value or excludes it.

<img alt="The data of a PostgreSQL table with five million rows, filtered with three conditions chosen from lists (tipo is equal to compra, creado on or after a date, usuario below 100), 1,120 matching rows counted and one column hidden" src="docs/readme/thunderdb-filters.png" width="100%">

**Tabs.** Several connections open at once, each in its own tab. Drag tabs to reorder them, and open the same collection
or table more than once to compare.

**Connections.** The sidebar lists them by kind or all together. Mark the ones you use most as favorites to keep them in
their own group at the top, keep the rest in folders that collapse one by one or all at once, and drag connections and folders to put them
in any order or in another folder. Choose several with their box, Ctrl+Click or Shift+Click to open, move or delete them
together.

**Help inside.** The question mark in the status bar opens a section that explains every feature, with a search.

**Safe by default**

- **Read-only connections** for all three: an allow-list of commands, checked twice (the buttons disappear and the
  logic refuses the change).
- **Dangerous commands ask first**: `DROP`, `TRUNCATE`, `UPDATE` or `DELETE` without `WHERE`, `FLUSHALL`, `dropDatabase`
  (where you must type the database's name), and more.
- **Edits never overwrite someone else's change.** Redis edits use `WATCH`/`MULTI`, PostgreSQL edits check the values
  that were read, MongoDB replaces only the document as it was read. If anything changed, nothing is saved and you are told.
- **Passwords and connection strings** go to the system keyring (Windows Credential Manager, macOS Keychain, Secret
  Service on Linux), never to a settings file.

## Download

**Windows 10 and 11.** Pick the file for your PC: **x64** for almost every PC, **ARM64** for Windows on Arm
(Snapdragon laptops, Surface Pro X…).

| | x64 | ARM64 | |
|---|---|---|---|
| **Installer** (recommended) | [ThunderDB-Setup-x64.exe](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-Setup-x64.exe) | [ThunderDB-Setup-arm64.exe](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-Setup-arm64.exe) | For your user, no administrator rights. Start menu, optional desktop icon, uninstall from Settings › Apps. |
| **MSI** | [ThunderDB-x64.msi](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-x64.msi) | [ThunderDB-arm64.msi](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-arm64.msi) | For all users of the PC, and for companies: Group Policy, Intune or `msiexec /i ThunderDB-x64.msi /qn`. |
| **Portable ZIP** | [ThunderDB-portable-x64.zip](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-portable-x64.zip) | [ThunderDB-portable-arm64.zip](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-portable-arm64.zip) | Unzip anywhere and run `thunderdb.exe`. Settings stay in its `data` folder. |

**Unsigned, so SmartScreen warns on the first run.** If Windows says "Windows protected your PC", click **More info**,
then **Run anyway**. If Chrome says the file "isn't commonly downloaded", choose **Keep**. Before you do, you can compare
the file's SHA-256 with the one in the release notes:

```powershell
Get-FileHash .\ThunderDB-Setup-x64.exe
```

**Updates.** ThunderDB checks GitHub for a new release when it starts, and again whenever you click the version in the
status bar or *Check for updates* in Settings › About. Installed with the installer, **Update now** downloads the new
installer, checks it against the release's SHA-256, then closes ThunderDB, updates it and opens it again; the MSI and the
portable ZIP open the download page instead. Nothing is downloaded until you ask, and you can turn the startup check off
in Settings.

**Linux** (x64 and ARM64, any distribution with glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36…):

| | x64 | ARM64 |
|---|---|---|
| AppImage, one file for any distribution | [ThunderDB-linux-x64.AppImage](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-linux-x64.AppImage) | [ThunderDB-linux-arm64.AppImage](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-linux-arm64.AppImage) |
| .deb, for Debian, Ubuntu and Mint | [ThunderDB-linux-x64.deb](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-linux-x64.deb) | [ThunderDB-linux-arm64.deb](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-linux-arm64.deb) |
| .tar.gz, just the executable | [ThunderDB-linux-x64.tar.gz](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-linux-x64.tar.gz) | [ThunderDB-linux-arm64.tar.gz](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-linux-arm64.tar.gz) |

Make the AppImage executable (file properties, or `chmod +x`) and open it; install the .deb with your software center or
`sudo apt install ./ThunderDB-linux-x64.deb`. Saving passwords needs a secret service (GNOME Keyring, KWallet) and the file
dialogs need `zenity` or the `xdg-desktop-portal` of your desktop; GNOME and KDE bring both. On WSL, `sudo apt install zenity`.

**macOS (beta)** 11 or newer, Apple Silicon and Intel: [ThunderDB-macos-universal.dmg](https://github.com/oscar-develop/thunderdb/releases/latest/download/ThunderDB-macos-universal.dmg). Drag ThunderDB to Applications.
It is not notarized by Apple yet, so the first time macOS refuses to open it: go to **System Settings › Privacy & Security**
and choose **Open Anyway**.

The macOS version is in testing: GitHub builds it, but nobody has tried it by hand on a Mac yet. The Linux version has had
much less use than the Windows one, and its ARM64 build has not been tried on a real machine. Please
[report](https://github.com/oscar-develop/thunderdb/issues/new/choose) anything odd.

**Update now** also works there: the .deb is installed with `apt`, which asks for your password in a window or in a terminal,
and the AppImage and the macOS app are replaced where they are. With the .tar.gz the download page is opened. On WSL, links
open in the browser of Windows (or in the one of `$BROWSER`), and the first time a password is saved the system asks you to
choose one for its keyring; it asks for it again after WSL restarts.

## Build from source

You need [Rust](https://rustup.rs) 1.96 or newer and a C compiler:

- **Windows:** Visual Studio Build Tools with the "Desktop development with C++" workload.
- **macOS:** `xcode-select --install`.
- **Linux (Debian/Ubuntu):** `sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev libxcursor-dev libxrandr-dev libxi-dev libx11-dev libgl1-mesa-dev libdbus-1-dev`.
  Saving passwords needs a secret service (GNOME Keyring, KWallet…) and the save dialog needs `zenity` or `xdg-desktop-portal`, which GNOME and KDE already have.

```powershell
git clone https://github.com/oscar-develop/thunderdb
cd thunderdb
cargo run --release
```

The executable ends up in `target/release/`. The Windows installer, MSI and ZIP are made by
[`packaging/windows/package.ps1`](packaging/windows/package.ps1) (Inno Setup and WiX), the same script the release workflow uses.

## Under the hood

<details>
<summary><b>Keyboard</b></summary>

| Keys | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>W</kbd> | Close the tab |
| <kbd>Ctrl</kbd>+<kbd>Tab</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Tab</kbd> | Next / previous tab |
| <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | Run the statement under the cursor, or the selection |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> | Run the whole script |
| <kbd>Ctrl</kbd>+<kbd>E</kbd> | Show the plan (`EXPLAIN`) |
| <kbd>Ctrl</kbd>+<kbd>Space</kbd> | Suggest names |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd> | Format the SQL |
| <kbd>Tab</kbd> in a console | Accept the suggested command |
| Double-click / <kbd>Enter</kbd> on a cell | Open the cell viewer |
| Double-click a table or collection | Open its data |
| <kbd>F12</kbd> | Performance panel |

</details>

<details>
<summary><b>Where your data is stored</b></summary>

Settings, connection profiles, per-connection history and pinned columns are JSON files in `%APPDATA%\ThunderDB\config`
(Windows), `~/.config/thunderdb` (Linux) or `~/Library/Application Support/ThunderDB` (macOS). The portable ZIP keeps them in
its `data` folder instead. Passwords and connection strings are only ever in the system keyring.

ThunderDB sends nothing anywhere except your own database connections and, if the update check is on, one request to
GitHub at startup to read the latest release's version number (the releases page, or `api.github.com` if that fails).
Downloads from GitHub happen only when you choose **Update now**.

</details>

<details>
<summary><b>Architecture</b></summary>

| Folder | What is in it |
|---|---|
| `crates/core` | Profiles, secrets, storage, messaging between the window and the workers, the module contract |
| `crates/redis`, `crates/postgres`, `crates/mongo` | The logic of each database. They don't depend on the UI |
| `app` | The interface ([egui](https://github.com/emilk/egui) with glow). `widgets/` holds the shared table, tree, list, editor and console |
| `vendor/mongodb` | The official MongoDB driver, patched to accept servers older than 4.4 ([vendor/PATCHES.md](vendor/PATCHES.md)) |
| `packaging/windows` | Installer (Inno Setup), MSI (WiX) and the script that builds them with the ZIP |

Built on [tokio](https://tokio.rs), [redis-rs](https://github.com/redis-rs/redis-rs),
[tokio-postgres](https://github.com/sfackler/rust-postgres), the official [MongoDB driver](https://github.com/mongodb/mongo-rust-driver)
and [rustls](https://github.com/rustls/rustls) with aws-lc-rs for every TLS connection, checked against the system's certificates.
A new database is a crate with its logic plus a view in `app/src/modules`, registered with one line; the core doesn't change.
[CONTRIBUTING.md](CONTRIBUTING.md) explains how.

</details>

## Status

ThunderDB 1.0 is the first public release. Redis, PostgreSQL and MongoDB are complete and tested against Redis 6 and 8,
Valkey 8, PostgreSQL 17, and MongoDB 3.6, 4.0, 4.2, 4.4 and 8. Not tested yet: macOS and Linux by hand, remote servers with real latency,
PostgreSQL older than 17, and MongoDB replica sets, sharding or TLS. Bug reports for any of these are very welcome.

Next: an HTTP client module, and more databases.

## Contributing

Bug reports, ideas and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md). To report a security problem
privately, see [SECURITY.md](SECURITY.md).

## License

ThunderDB is free software, licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT license](LICENSE-MIT)

at your option. Unless you say otherwise, any contribution you submit for inclusion in ThunderDB is dual-licensed as above,
without any additional terms or conditions.
