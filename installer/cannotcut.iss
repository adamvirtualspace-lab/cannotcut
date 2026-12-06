; The cannotcut installer, made with Inno Setup 6 (https://jrsoftware.org/isinfo.php).
;
; package.ps1 builds it after gathering the program's files; to build it by hand:
;   ISCC.exe /DAppVersion=0.1.0 /DSourceDir=<the gathered folder> /DOutputDir=<where to> installer\cannotcut.iss
;
; It installs for the person running it alone, with no administrator prompt, into
; %LOCALAPPDATA%\Programs\cannotcut, adds a Start menu entry and (unless unticked) a desktop
; shortcut, and an uninstaller in Settings > Apps.

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef SourceDir
  #error Give the folder of files to install: /DSourceDir=...
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#define Assets AddBackslash(SourcePath) + "..\crates\cannotcut-app\assets"
#define Site "https://github.com/adamvirtualspace-lab/cannotcut"

[Setup]
; Never change this: Windows knows the installed app by it, for upgrades and uninstalling.
AppId={{AF88AA37-8834-47CC-B924-8B3C710E8F6B}
AppName=cannotcut
AppVersion={#AppVersion}
AppVerName=cannotcut {#AppVersion}
AppPublisher=The cannotcut authors
AppPublisherURL={#Site}
AppSupportURL={#Site}/issues
AppUpdatesURL={#Site}/actions/workflows/windows.yml
AppCopyright=Copyright (c) 2026 The cannotcut authors
; For this user only: no administrator needed, and {autopf} is their own Programs folder.
PrivilegesRequired=lowest
DefaultDirName={autopf}\cannotcut
DisableProgramGroupPage=yes
DisableWelcomePage=no
DisableReadyPage=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename=cannotcut-{#AppVersion}-setup
SetupIconFile={#Assets}\cannotcut.ico
WizardImageFile={#Assets}\wizard-large.bmp
WizardSmallImageFile={#Assets}\wizard-small.bmp
WizardStyle=modern
UninstallDisplayIcon={app}\cannotcut.exe
UninstallDisplayName=cannotcut
; An open cannotcut is closed (after asking) before its files are replaced, and opened again.
CloseApplications=yes
RestartApplications=yes
Compression=lzma2/max
SolidCompression=yes
VersionInfoVersion={#AppVersion}
VersionInfoProductName=cannotcut
VersionInfoDescription=cannotcut setup
VersionInfoCompany=The cannotcut authors
VersionInfoCopyright=Copyright (c) 2026 The cannotcut authors

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
; The program, the FFmpeg libraries beside it, its MCP server and the licences. A portable
; copy's portable.txt is left out, so the installed one keeps its settings in AppData.
Source: "{#SourceDir}\*"; DestDir: "{app}"; Excludes: "portable.txt"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\cannotcut"; Filename: "{app}\cannotcut.exe"; Comment: "Edit videos"
Name: "{autodesktop}\cannotcut"; Filename: "{app}\cannotcut.exe"; Comment: "Edit videos"; Tasks: desktopicon

[Run]
Filename: "{app}\cannotcut.exe"; Description: "{cm:LaunchProgram,cannotcut}"; Flags: nowait postinstall skipifsilent
