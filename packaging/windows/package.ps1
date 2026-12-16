# Packages an already built thunderdb.exe: installer (Inno Setup), MSI (WiX 5) and portable ZIP.
# Used by the release workflow, and can be run by hand:
#
#   powershell -ExecutionPolicy Bypass -File packaging\windows\package.ps1 -Arch x64 -Exe target\release\thunderdb.exe
#
# Needs Inno Setup 6.3+ (iscc) and WiX 5 (dotnet tool install --global wix --version 5.0.2).
# File names carry no version, so that the links
# releases/latest/download/<file> always work.
param(
    [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch,
    [Parameter(Mandatory)][string]$Exe,
    [string]$OutDir = 'dist',
    [string]$Version
)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
if (-not $Version) {
    $Version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version = "(.+)"' |
        Select-Object -First 1).Matches[0].Groups[1].Value
}
$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
Write-Host "ThunderDB $Version ($Arch) from $Exe"

# Portable ZIP: with the data folder, settings are kept next to the executable.
$stage = Join-Path ([System.IO.Path]::GetTempPath()) "thunderdb-$Arch-$([guid]::NewGuid())"
$app = Join-Path $stage 'ThunderDB'
New-Item -ItemType Directory -Force (Join-Path $app 'data') | Out-Null
Copy-Item $Exe (Join-Path $app 'thunderdb.exe')
Copy-Item (Join-Path $root 'LICENSE-MIT'), (Join-Path $root 'LICENSE-APACHE') $app
Set-Content -Encoding utf8 (Join-Path $app 'data\README.txt') @'
Portable mode: ThunderDB keeps its settings and connections in this folder.
Delete this folder to use the normal settings folder (%APPDATA%\ThunderDB) instead.
Passwords are always stored in the Windows Credential Manager, never here.
'@
$zip = Join-Path $OutDir "ThunderDB-portable-$Arch.zip"
Remove-Item $zip -ErrorAction SilentlyContinue
Compress-Archive -Path $app -DestinationPath $zip
Remove-Item -Recurse -Force $stage

# Per-user installer (Inno Setup)
$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) {
    $iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") |
        Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $iscc) { throw 'Inno Setup (ISCC.exe) not found' }
& $iscc /Q "/DAppVersion=$Version" "/DArch=$Arch" "/DSourceExe=$Exe" "/DOutputDir=$OutDir" (Join-Path $PSScriptRoot 'thunderdb.iss')
if ($LASTEXITCODE) { throw "Inno Setup failed ($LASTEXITCODE)" }

# Per-machine MSI (WiX)
$msi = Join-Path $OutDir "ThunderDB-$Arch.msi"
Push-Location $PSScriptRoot
try {
    wix build thunderdb.wxs -arch $Arch -d "Version=$Version" -d "SourceExe=$Exe" -o $msi
    if ($LASTEXITCODE) { throw "WiX failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}
Remove-Item (Join-Path $OutDir "ThunderDB-$Arch.wixpdb") -ErrorAction SilentlyContinue

Get-ChildItem $OutDir -Filter "*$Arch*" | ForEach-Object { Write-Host "  $($_.Name)  $([math]::Round($_.Length / 1MB, 1)) MB" }
