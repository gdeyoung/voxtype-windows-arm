# Voxtype for Windows on ARM64

Push-to-talk voice-to-text for Windows 11 on ARM64 (Snapdragon X, etc.).
This is a port of [Voxtype](https://github.com/peteonrails/voxtype) — the
upstream project targets Linux and macOS. This repository carries the
Windows port.

**Version 0.1.2.** The port has its own release line and does not track
upstream's version numbers.

Only the Windows build lives here. Upstream's macOS, Linux and Nix CI is
not carried over — it does not apply to this repository, and the port's
`.github/workflows` holds a single workflow that builds the Windows ARM64
binaries and the installer.

## What works

- A **notification-area icon** in the system tray, drawn with the native
  Win32 `Shell_NotifyIconW` API. Clicking it opens the settings window; its
  menu starts and stops dictation and quits the daemon. The Start menu also
  provides separate **Voxtype** and **Voxtype Settings** shortcuts.
- Native Win32 on-screen display (the waveform overlay), written directly
  against the `windows` crate — no Electron, no WPF, no Qt.
- Global hotkey on the **Copilot key** (the physical key above the arrow
  keys), detected by sequence so the key still works as Copilot for
  everything else. On Windows, an optional secondary key such as the Razer
  **APPS** key can be configured alongside it with `hotkey.secondary_key`.
- Text output via `SendInput`, with a clipboard fallback.
- A native **settings GUI** (`voxtype-settings-win.exe`) built on the same
  config schema the TUI uses.
- Audio capture, the Whisper/Parakeet transcription engines, and the
  daemon's IPC are the upstream implementation, unchanged.

## The three binaries

The install ships three executables: the daemon, its overlay helper, and a
separate settings window:

| Binary | What it is |
| --- | --- |
| `voxtype.exe` | The app: the command line, and the background daemon that holds the hotkey, the overlay and the tray icon |
| `voxtype-osd-win.exe` | The overlay renderer, a child the daemon supervises so a crash in the drawing code cannot take dictation down |
| `voxtype-settings-win.exe` | The settings window, launched on demand |

The daemon starts at sign-in and brings up the notification-area icon. The
Start menu includes a **Voxtype** shortcut that starts the daemon and a
separate **Voxtype Settings** shortcut that opens only the settings window.

## The notification-area icon

The daemon owns the icon, because the daemon is the thing that is always
running. Clicking it opens the settings window. Right-clicking it opens a
menu:

- **Settings…** — the settings window.
- **Start dictation** — begins a recording, the same as the hotkey. While a
  recording is running the item reads **Stop dictation**.
- **Open logs folder** — the runtime directory, with the daemon's log.
- **Restart Voxtype** — restarts the daemon, which is how a setting that
  needs a restart takes effect.
- **Quit Voxtype** — stops the daemon.

The icon itself shows what the daemon is doing: the idle icon when it is
ready, the recording icon while it is capturing, and a tooltip that names the
current state.

## The command line

`voxtype.exe` is also a normal command line, and it talks to the same daemon
the icon belongs to:

| Command | What it does |
| --- | --- |
| `voxtype settings` | Opens the settings window |
| `voxtype status` | Prints the daemon's state (`idle`, `recording`, …) |
| `voxtype record start` / `stop` | Starts and stops a recording |
| `voxtype daemon` | Runs the daemon in the foreground |
| `voxtype doctor` | Checks the install: engine, hotkey, output method |
| `voxtype config` | Reads and writes the config file |

The daemon takes a single-instance lock in its runtime directory and writes
its PID there, which is how these commands find it. A stale lock left by a
daemon that crashed is reclaimed on the next start.

## The settings GUI

`voxtype-settings-win.exe` opens a window with the whole config schema
laid out in twelve tabs, driven by the same schema the TUI reads:

| Tab | What it holds |
| --- | --- |
| Engine | Transcription engine, model, device, language, and the engine's own options |
| Hotkey | The built-in hotkey listener and its key chords |
| Audio | Input device, sample rate, channels, and the VAD-adjacent audio options |
| Output | Delivery mode, the type-in delay, and the clipboard fallback |
| Text Cleanup | The post-transcription cleanup passes |
| VAD | Voice activity detection thresholds |
| Meeting | Meeting mode and its related settings |
| History | Dictation history capture |
| Notifications | Desktop and sound notifications |
| OSD | The on-screen display overlay |
| Status | Tray icon and status reporting |
| Advanced | GPU isolation and other uncommon settings |

Pick a key, edit it on the right, press **Save**. The daemon picks the
change up on its next start. **Reload** re-reads the file from disk.


## What does not work yet

- **Meeting mode** — no diarization on Windows.
- **History** — the `voxtype history` command is disabled on Windows.
- **Cloud engines** — the port is offline-first; remote endpoints are not
  wired up.

## Install

Download `Voxtype-0.1.2-arm64-setup.exe` from the
[releases page](https://github.com/gdeyoung/voxtype-windows-arm/releases)
and run it.

The installer is a per-user install: no administrator rights, no UAC
prompt. It lands in `%LOCALAPPDATA%\Programs\Voxtype` and, if you leave
**Start Voxtype when you sign in** ticked, adds a logon entry under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

It is **ARM64-only**. The installer refuses to run on x64 Windows, where
the binaries could never start.

One optional step asks for administrator consent: **Register the
microphone self-heal and daemon watchdog tasks**. It registers two
scheduled tasks — one restarts the Windows audio service when the
microphone stops delivering audio, the other relaunches the daemon if it
crashes. Everything else in the install is per-user. See
[docs/WINDOWS_AUDIO.md](docs/WINDOWS_AUDIO.md).

To uninstall, use the Start-menu entry. It removes the files and the logon
entry.

## Use

1. Sign in. The daemon starts and puts an icon in the notification area.
2. Click that icon to open the settings window.
3. Pick a transcription engine and a model on the **Engine** tab.
4. Press **Save**. The daemon picks the change up on its next start.
5. Hold the **Copilot key** or the configured secondary **APPS** key and speak.
   Release it and the text lands in whatever window has focus.

## Build from source

### Requirements

| Tool | Version | Notes |
| --- | --- | --- |
| Rust | stable | `rustup target add aarch64-pc-windows-msvc` |
| Visual Studio Build Tools | 2022 or 2026 | with the **ARM64 C++ build tools** workload |
| Inno Setup | 6.x | `winget install JRSoftware.InnoSetup` — only needed for the installer |

The `ring` crate compiles C for the target and does not find Visual
Studio's ARM64 `clang.exe` on its own, so `build_release_win.bat` points
the `cc` crate at it explicitly.

### One command

```
build_release_all.bat
```

That builds the three release binaries and then the installer. Output:

```
target\aarch64-pc-windows-msvc\release\voxtype.exe
target\aarch64-pc-windows-msvc\release\voxtype-osd-win.exe
target\aarch64-pc-windows-msvc\release\voxtype-settings-win.exe
installer\output\Voxtype-0.1.2-arm64-setup.exe
```

### By hand

```
build_release_win.bat
"%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" installer\voxtype.iss
```

### From PowerShell

```powershell
$env:CC_aarch64_pc_windows_msvc = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\Llvm\ARM64\bin\clang.exe"
$env:RUST_MIN_STACK = 33554432
cargo build --release --target aarch64-pc-windows-msvc `
  --bin voxtype --bin voxtype-osd-win --bin voxtype-settings-win
```

## Recreate the app on another device

Everything needed is in this repository. On a fresh Windows 11 ARM64
machine:

1. **Install the toolchain**
   - Rust: `rustup target add aarch64-pc-windows-msvc`
   - Visual Studio 2022 Build Tools with the ARM64 C++ workload
   - Inno Setup 6 (only for the installer)
2. **Clone and build**
   ```
   git clone https://github.com/gdeyoung/voxtype-windows-arm.git
   cd voxtype-windows-arm
   build_release_all.bat
   ```
3. **Install**
   ```
   installer\output\Voxtype-0.1.2-arm64-setup.exe
   ```

The GitHub Actions workflow in
`.github/workflows/build-windows-arm64.yml` does the same thing on a
`windows-11-arm` runner and uploads the installer as an artifact, so a
release can be cut without a local ARM64 machine. Tag the commit and push
the branch and **that one tag by name** to publish a release:

```
git tag -a v0.1.2 -m "Voxtype 0.1.2 - Windows on ARM64"
git push port windows-arm:main v0.1.2
```

Do not use `--tags` here. This repository also carries **upstream's**
tags (`v0.1.1` from 2025 through `v2.0.0-rc.5`, fetched from `origin`),
and the workflow runs on every `v*` tag pushed — `--tags` would publish
all of upstream's tags as releases of the port. For the same reason a
local `v0.1.2` may already exist before the port's release is tagged
(`git tag v0.1.2` fails with "already exists"): that one is upstream's,
not on this branch — `git tag -d v0.1.2` removes it, and it can be
re-fetched from `origin` at any time.

## Layout

| Path | What it is |
| --- | --- |
| `src/bin/voxtype_settings_win.rs` | The settings GUI. A Win32 window built on the `windows` crate. |
| `src/bin/voxtype_osd_win.rs` | The on-screen display overlay. |
| `src/hotkey_windows.rs` | Copilot-key hotkey with sequence detection. |
| `src/output/mod.rs` | `SendInput` text output and the clipboard fallback. |
| `src/setup/autostart_windows.rs` | The logon entry under `HKCU\...\Run`. |
| `installer/voxtype.iss` | The Inno Setup script. |
| `installer/RELEASE_NOTES.md` | The release body. Shared by the CI release job and `publish_release.py`. |
| `publish_release.py` | Creates the GitHub release and attaches the installer. |
| `build_release_win.bat` | Release build for the three binaries. |
| `build_release_all.bat` | Release build plus the installer. |

## Configuration

The daemon reads `~/.config/voxtype/config.toml`. The settings GUI edits
that same file through the same validation the TUI uses, so the two can
never disagree about what a valid value is.

The Windows port supports a primary hotkey and an optional secondary hotkey.
For example, the right Copilot key and the Razer APPS key can both trigger
the same push-to-talk recording flow:

```toml
[hotkey]
key = "COPILOT"
secondary_key = "APPS"
```

`APPS` is the Windows Applications key (`VK_APPS`, `0x5D`). Omit
`secondary_key` to disable the alternative key. After changing either value,
restart Voxtype.

On the RTX Spark laptops (NVIDIA N1X, Cirrus CS42L43 SoundWire codec) these
three blocks make dictation instant and self-recovering — what each does
and how to verify it is in [docs/WINDOWS_AUDIO.md](docs/WINDOWS_AUDIO.md):

```toml
[audio]
warm_capture = true     # keep the mic open; key-down starts recording in ~50 ms
pre_roll_ms = 200       # include the last 200 ms before the press
mic_autofix = true      # restart the audio service after 3 silent recordings
mic_autofix_strikes = 3

[vad]
enabled = true          # silent holds type nothing instead of hallucinations
backend = "energy"
```

The same settings are available through the CLI:

```
voxtype config set hotkey.secondary_key APPS
voxtype config get hotkey.key
voxtype config get hotkey.secondary_key
voxtype settings             # open the settings window
voxtype config              # show the resolved config
voxtype config get engine   # read one key
voxtype config set engine whisper
voxtype doctor              # check the install
voxtype install             # start at logon
voxtype uninstall           # remove the logon entry
```

## License

MIT. See [LICENSE](LICENSE).

Upstream Voxtype is MIT-licensed and copyright its contributors; this port
is maintained separately by Greg DeYoung.
