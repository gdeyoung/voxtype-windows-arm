; Inno Setup script for the Voxtype Windows-on-ARM64 port.
;
; Build the release binaries first:
;     build_release_win.bat
; Then compile this script:
;     "%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" installer\voxtype.iss
;
; The output lands in installer\output\Voxtype-0.1.0-arm64-setup.exe.

#define AppName "Voxtype"
#define AppVersion "0.1.0"
#define AppPublisher "Greg DeYoung"
#define AppExeName "voxtype.exe"
#define AppSettingsExeName "voxtype-settings-win.exe"
#define AppOsdExeName "voxtype-osd-win.exe"
#define AppRepo "https://github.com/gdeyoung/voxtype-windows-arm"

[Setup]
AppId={{7C2E4B18-9A3D-4F51-9C6E-2B7A8D5F1E40}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppRepo}
AppSupportURL={#AppRepo}
AppUpdatesURL={#AppRepo}
VersionInfoVersion={#AppVersion}
; Per-user install: no elevation, no UAC prompt, and the logon entry
; (HKCU\...\Run) lives in the same user's hive as the install.
DefaultDirName={localappdata}\Programs\Voxtype
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
OutputDir=output
OutputBaseFilename=Voxtype-{#AppVersion}-arm64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; The port is ARM64-only. An x64 Windows machine cannot run ARM64
; binaries, so refuse to install there rather than producing an app that
; will not start.
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
PrivilegesRequired=lowest
UninstallDisplayIcon={app}\{#AppSettingsExeName}
MinVersion=10.0.17763

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional icons:"
Name: "autostart"; Description: "Start Voxtype when you sign in"; GroupDescription: "Startup:"

[Files]
; The daemon, the OSD and the settings GUI.
Source: "..\target\aarch64-pc-windows-msvc\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\aarch64-pc-windows-msvc\release\{#AppSettingsExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\aarch64-pc-windows-msvc\release\{#AppOsdExeName}"; DestDir: "{app}"; Flags: ignoreversion

; Docs that ship with the install.
Source: "..\README.md"; DestDir: "{app}"; DestName: "README.md"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE"; Flags: ignoreversion

[Icons]
Name: "{group}\Voxtype Settings"; Filename: "{app}\{#AppSettingsExeName}"
Name: "{group}\Uninstall Voxtype"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Voxtype Settings"; Filename: "{app}\{#AppSettingsExeName}"; Tasks: desktopicon

[Run]
; Register the daemon to start at sign-in so dictation is always available.
Filename: "{app}\{#AppExeName}"; Parameters: "install"; Flags: runhidden waituntilterminated; Tasks: autostart
; Start the daemon now, so the notification-area icon is there the moment
; the install finishes rather than at the next sign-in.
Filename: "{app}\{#AppExeName}"; Parameters: "daemon"; Flags: runhidden nowait; Tasks: autostart
; Open the settings GUI on first run so the user can pick an engine.
Filename: "{app}\{#AppSettingsExeName}"; Description: "Launch the Voxtype settings"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Stop the daemon before its files are removed: Windows will not delete a
; running executable, and the overlay process would be left behind.
Filename: "powershell"; Parameters: "-NoProfile -ExecutionPolicy Bypass -Command ""Get-Process voxtype* -ErrorAction SilentlyContinue | Stop-Process -Force"""; Flags: runhidden waituntilterminated; RunOnceId: "StopDaemon"
Filename: "{app}\{#AppExeName}"; Parameters: "uninstall"; Flags: runhidden waituntilterminated; RunOnceId: "RemoveStartupEntry"
