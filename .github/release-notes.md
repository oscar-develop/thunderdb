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

> [!NOTE]
> ThunderDB is not code-signed yet, so SmartScreen may warn on the first run: choose **More info → Run anyway**.
> Some antivirus engines may flag new unsigned builds; it is a false positive. Compare the SHA-256 below with your download and check the VirusTotal scan.
> Only download ThunderDB from this repository's Releases or from [thundercode.es/thunderdb](https://thundercode.es/thunderdb).
