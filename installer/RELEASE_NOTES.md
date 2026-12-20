First release of the Windows-on-ARM64 port of Voxtype.

**ARM64 only.** The installer refuses to run on x64 Windows, where the
binaries could never start.

### What's in it

- Native Win32 on-screen display (waveform overlay), no Electron or Qt
- Global hotkey on the **Copilot key**, detected by sequence so the key
  still works as Copilot for everything else
- Text output via `SendInput`, with a clipboard fallback
- A native **settings GUI** built on the same config schema the TUI uses
- A per-user installer: no administrator rights, no UAC prompt
- Logon registration through `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`

### Install

Run `Voxtype-0.1.0-arm64-setup.exe`. It installs to
`%LOCALAPPDATA%\Programs\Voxtype`, optionally registers the daemon to
start at sign-in, and opens the settings GUI so you can pick an engine.

### Not yet

Meeting mode, dictation history, and the cloud engines are not wired up on
Windows in this release.
