First release of the Windows-on-ARM64 port of Voxtype.

**ARM64 only.** The installer refuses to run on x64 Windows, where the
binaries could never start.

### What's in it

- A **notification-area icon** in the system tray, drawn with the native
  Win32 `Shell_NotifyIconW` API. Clicking it opens the settings window; its
  menu starts and stops dictation, restarts the daemon so a setting that
  needs a restart takes effect, and quits it. It is the app's one front door
  on Windows
- Native Win32 on-screen display (waveform overlay), no Electron or Qt
- Global hotkey on the **Copilot key**, detected by sequence so the key
  still works as Copilot for everything else
- Text output via `SendInput`, with a clipboard fallback
- A native **settings GUI** built on the same config schema the TUI uses
- A per-user installer: no administrator rights, no UAC prompt
- Logon registration through `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
- A real single-instance lock, so a second daemon refuses to start and the
  command line can find the running one
- `voxtype record start` / `stop` work from the terminal, and the daemon
  shuts its overlay process down with it instead of orphaning it

### Install

Run `Voxtype-0.1.0-arm64-setup.exe`. It installs to
`%LOCALAPPDATA%\Programs\Voxtype`, optionally registers the daemon to
start at sign-in, and opens the settings GUI so you can pick an engine.

### The three binaries

The install ships three executables, but they are not three applications to
open. `voxtype.exe` is the app: the command line and the background daemon
that holds the hotkey, the overlay and the tray icon.
`voxtype-osd-win.exe` is the overlay renderer, a supervised child so a crash
in the drawing code cannot take dictation down.
`voxtype-settings-win.exe` is the settings window, launched on demand.

### Not yet

Meeting mode, dictation history, and the cloud engines are not wired up on
Windows in this release.
