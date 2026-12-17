; ThunderDB installer, for Inno Setup 6.3 or later.
;
; Installs per user, without administrator rights (in %LOCALAPPDATA%\Programs).
; If the user chooses so in the first dialog, it can also be installed for everyone.
;
; Built by package.ps1, which passes:
;   /DAppVersion=1.0.0  /DArch=x64|arm64  /DSourceExe=<path to the exe>  /DOutputDir=<folder>

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\thunderdb.exe"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

[Setup]
; Never change: it identifies the installation for upgrades and uninstalls.
AppId={{FE87BD19-F398-43D2-B20A-6C4636517B15}
AppName=ThunderDB
AppVersion={#AppVersion}
AppVerName=ThunderDB {#AppVersion}
AppPublisher=Thundercode
AppPublisherURL=https://thundercode.es/thunderdb
AppSupportURL=https://github.com/oscar-develop/thunderdb/issues
AppUpdatesURL=https://thundercode.es/thunderdb
DefaultDirName={autopf}\ThunderDB
DefaultGroupName=ThunderDB
DisableProgramGroupPage=yes
DisableWelcomePage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename=ThunderDB-Setup-{#Arch}
SetupIconFile=..\..\assets\brand\icon.ico
UninstallDisplayIcon={app}\thunderdb.exe
UninstallDisplayName=ThunderDB
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; If ThunderDB is open during an upgrade, it offers to close it.
CloseApplications=yes
RestartApplications=no
VersionInfoVersion={#AppVersion}
VersionInfoCompany=Thundercode
VersionInfoDescription=ThunderDB Setup
VersionInfoProductName=ThunderDB
VersionInfoCopyright=Copyright (c) 2026 Thundercode

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "catalan"; MessagesFile: "compiler:Languages\Catalan.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "thunderdb.exe"; Flags: ignoreversion
Source: "..\..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\ThunderDB"; Filename: "{app}\thunderdb.exe"
Name: "{autodesktop}\ThunderDB"; Filename: "{app}\thunderdb.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\thunderdb.exe"; Description: "{cm:LaunchProgram,ThunderDB}"; Flags: nowait postinstall skipifsilent
; After an update started from ThunderDB itself (silent, with /RELAUNCH=1), it opens again.
Filename: "{app}\thunderdb.exe"; Flags: nowait; Check: ShouldRelaunch

[Code]
function ShouldRelaunch: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:RELAUNCH|0}') = '1');
end;
