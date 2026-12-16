<!--
  Text for the pinned issue about false positives. Create the issue with this title and this
  body, pin it (Pin issue) and update it when something changes.
  Title: Antivirus and SmartScreen warnings are false positives
-->
**If Microsoft Defender SmartScreen, Chrome or an antivirus program warns about ThunderDB, it is a false positive**, as
long as the file came from this repository's [Releases](https://github.com/oscar-develop/thunderdb/releases) or from
[thundercode.es/thunderdb](https://thundercode.es/thunderdb).

**Why:** ThunderDB is new and not code-signed yet. Windows has no publisher to show and no reputation for a new file, so
SmartScreen says "Windows protected your PC", and some engines flag new unsigned programs that open network connections
from heuristics alone.

**What you can do:** compare the file's SHA-256 with the one at the end of the release notes (`Get-FileHash <file>` in
PowerShell), open its VirusTotal link there, or build from source. To run it: **More info → Run anyway**.

**What we do:** every file is built by GitHub Actions from this repository, no packer is used, and every flagged file is
reported to Microsoft and to the vendor that flags it.

**Status:**
- [ ] vX.Y.Z reported to Microsoft (submission ID …), result: …

Nobody from ThunderDB will ever ask you to paste a command into PowerShell or the Run box, or to turn off your antivirus.

Full explanation: [docs/ANTIVIRUS.md](https://github.com/oscar-develop/thunderdb/blob/main/docs/ANTIVIRUS.md). If your
antivirus flags a release, please comment here with its name, the detection name and the file.
