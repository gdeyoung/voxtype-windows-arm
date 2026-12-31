## 0.1.2

Fixes the 0.1.1 installer. No change to the program itself.

- **The task registration step now works.** In 0.1.1 the post-install
  step that registers the `VoxTypeFixAudio` and `VoxTypeWatchdog` tasks
  (`vt_setup_tasks.vbs`) failed silently: the script called a method its
  object does not have, so no UAC prompt appeared and nothing was
  registered. It now raises the prompt, and if the prompt is declined or
  cannot be shown, the outcome is written to `setup_tasks.result.txt`
  next to the installed files.

If you installed 0.1.1 and ticked that step, nothing was registered: run
this installer over the existing install and tick the step again (one
UAC prompt), or run `vt_setup_tasks.vbs` from the install folder.

## 0.1.1

Reliability release for the microphone on Windows-on-ARM64 laptops with a
SoundWire codec (Snapdragon X, NVIDIA N1X). No new features.

- **Instant start.** The microphone is kept open between recordings
  (`audio.warm_capture`, 200 ms of pre-roll), so a Copilot-key hold starts
  capturing in about 50 ms instead of waiting ~1.2 s for the codec's DSP
  to wake.
- **Silent holds type nothing.** With `[vad] enabled = true,
  backend = "energy"`, a recording with no speech is discarded instead of
  being transcribed into hallucinated text.
- **Self-healing microphone.** After `audio.mic_autofix_strikes` (default 3)
  silent recordings in a row, the daemon restarts the Windows audio service
  through the `VoxTypeFixAudio` scheduled task and reopens the microphone.
  The same action is on the notification-area menu: **Fix microphone
  (restart audio service)**.
- **Daemon watchdog.** The `VoxTypeWatchdog` scheduled task relaunches the
  daemon if it crashes, and leaves it alone after **Quit**.
- **Installer.** One optional post-install step (one UAC prompt) registers
  the two tasks above. Everything else stays per-user.
- `voxtype config get` and `voxtype config` now report the new `[audio]`
  keys; the settings window shows them with their values.

Upgrade: run the installer over the existing install and tick the task
registration step. Background and verification steps:
[docs/WINDOWS_AUDIO.md](https://github.com/gdeyoung/voxtype-windows-arm/blob/main/docs/WINDOWS_AUDIO.md).

## 0.1.0 — first release

First release of the Windows-on-ARM64 port of Voxtype.

**ARM64 only.** The installer refuses to run on x64 Windows, where the
binaries could never start.

### What's in it

- A **notification-area icon** in the system tray, drawn with the native
  Win32 `Shell_NotifyIconW` API. Clicking it opens the settings window; its
  menu starts and stops dictation, restarts the daemon so a setting that
  needs a restart takes effect, and quits it. The Start menu also provides
  separate **Voxtype** and **Voxtype Settings** shortcuts.
- Native Win32 on-screen display (waveform overlay), no Electron or Qt
- Global hotkey on the **Copilot key**, detected by sequence so the key
  still works as Copilot for everything else, plus an optional secondary
  Windows hotkey such as the Razer **APPS** key (`hotkey.secondary_key`)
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
`%LOCALAPPDATA%\Programs\Voxtype`, creates Start-menu shortcuts for
**Voxtype** and **Voxtype Settings**, optionally registers the daemon to
start at sign-in, and opens the settings GUI so you can pick an engine.

### The three binaries

The install ships three executables: the daemon, its overlay helper, and a
separate settings window. `voxtype.exe` is the app: the command line and the
background daemon that holds the hotkey, the overlay and the tray icon.
`voxtype-osd-win.exe` is the overlay renderer, a supervised child so a crash
in the drawing code cannot take dictation down.
`voxtype-settings-win.exe` is the settings window, launched on demand and
independent of the daemon.

### Not yet

Meeting mode, dictation history, and the cloud engines are not wired up on
Windows in this release.
