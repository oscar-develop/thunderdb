<!--
  Template for each release's notes. The workflow replaces {{VERSION}} and appends
  the SHA-256 table with the VirusTotal links. Fill in "What's new" in the draft
  before publishing it.
-->
## What's new

- …

## Download

| Windows | x64 (most PCs) | ARM64 (Snapdragon, Surface Pro X…) |
|---|---|---|
| **Installer** (recommended, no admin rights) | [ThunderDB-Setup-x64.exe](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-Setup-x64.exe) | [ThunderDB-Setup-arm64.exe](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-Setup-arm64.exe) |
| **MSI** (all users, GPO / Intune) | [ThunderDB-x64.msi](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-x64.msi) | [ThunderDB-arm64.msi](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-arm64.msi) |
| **Portable ZIP** | [ThunderDB-portable-x64.zip](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-portable-x64.zip) | [ThunderDB-portable-arm64.zip](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-portable-arm64.zip) |

| Linux | x64 | ARM64 |
|---|---|---|
| **AppImage** (any distribution) | [ThunderDB-linux-x64.AppImage](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-linux-x64.AppImage) | [ThunderDB-linux-arm64.AppImage](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-linux-arm64.AppImage) |
| **.deb** (Debian, Ubuntu, Mint) | [ThunderDB-linux-x64.deb](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-linux-x64.deb) | [ThunderDB-linux-arm64.deb](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-linux-arm64.deb) |
| **.tar.gz** | [ThunderDB-linux-x64.tar.gz](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-linux-x64.tar.gz) | [ThunderDB-linux-arm64.tar.gz](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-linux-arm64.tar.gz) |

| macOS 11 or newer (beta) | Apple Silicon and Intel |
|---|---|
| **Disk image** | [ThunderDB-macos-universal.dmg](https://github.com/oscar-develop/thunderdb/releases/download/v{{VERSION}}/ThunderDB-macos-universal.dmg) |

> [!IMPORTANT]
> **The macOS version is in testing**: it is built automatically and has not been tried by hand on a Mac yet. If something fails, please [open an issue](https://github.com/oscar-develop/thunderdb/issues/new/choose).

> [!NOTE]
> ThunderDB is not code-signed yet, so SmartScreen may warn on the first run: choose **More info → Run anyway**.
> On macOS it is not notarized yet: the first time, allow it in **System Settings › Privacy & Security › Open Anyway**.
> Some antivirus engines may flag new unsigned builds; it is a false positive. Compare the SHA-256 below with your download and check the VirusTotal scan.
> Only download ThunderDB from this repository's Releases or from [thundercode.es/thunderdb](https://thundercode.es/thunderdb).
