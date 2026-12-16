# Antivirus and SmartScreen warnings

**Short version:** if Microsoft Defender SmartScreen, Chrome or an antivirus program warns about a ThunderDB download that
came from this repository's [Releases](https://github.com/oscar-develop/thunderdb/releases) or from
[thundercode.es/thunderdb](https://thundercode.es/thunderdb), it is a false positive.

## Why it happens

- **The files are not code-signed yet.** A code-signing certificate costs money every year, and free programs for open
  source projects take time. Without a signature, Windows has no publisher to show, so SmartScreen says
  "Windows protected your PC" and "Unknown publisher".
- **The files are new.** SmartScreen and Chrome trust files that many people have already downloaded. Every new release
  starts from zero, so the first people to download it see the warning, even for a signed file.
- **Heuristics guess.** Some antivirus engines flag new, unsigned programs that open network connections (ThunderDB
  connects to your databases) without having seen anything harmful in them. Names like `Wacatac`, `Sabsik` or anything
  ending in `!ml` are machine-learning guesses.

## How the files are made

- Every release file is built by [GitHub Actions](../.github/workflows/release.yml) from the tagged source in this
  repository. Nothing is built or uploaded from a personal computer.
- No packer such as UPX is used; the executable carries its version, description and publisher.
- Every release's notes end with the SHA-256 of each file and a link to its VirusTotal scan.
- False positives are reported to Microsoft and to the antivirus vendors involved as they appear.

## What you can check yourself

1. Download only from the [Releases](https://github.com/oscar-develop/thunderdb/releases) page or
   [thundercode.es/thunderdb](https://thundercode.es/thunderdb).
2. Compare the SHA-256 of your file with the one in the release notes:
   ```powershell
   Get-FileHash .\ThunderDB-Setup-x64.exe
   ```
3. Open the VirusTotal link next to it in the release notes.
4. Or [build ThunderDB from source](../README.md#build-from-source).

To run it: in "Windows protected your PC", click **More info**, then **Run anyway**. In Chrome, open the downloads list
and choose **Keep**.

**Nobody from ThunderDB will ever ask you to paste a command into PowerShell or the Run box, or to turn off your
antivirus.** A message that does is malware.

## For maintainers: after each release

1. Open the VirusTotal links in the release notes (or upload the files at <https://www.virustotal.com>). If an engine flags
   a file, report it to that vendor as a false positive; most have a form linked from the VirusTotal report.
2. If Microsoft Defender flags it, submit each flagged file at
   <https://www.microsoft.com/en-us/wdsi/filesubmission>: choose **Software developer**, product **Microsoft Defender
   Antivirus (Windows 10/11)**, detection **Incorrectly detected as malware/malicious**, and give the detection name and the
   release URL. The analysis usually takes a few days.
3. SmartScreen reputation cannot be requested; it grows as people download and run the file. The same form, with
   **Microsoft Defender SmartScreen** as the product, can be used if a file is blocked outright instead of warned about.
