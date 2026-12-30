# Audio on the Windows ARM64 port: instant start, silence gate, self-heal

The microphone path is the part of the Windows port that the hardware makes
hard. This page explains what the machine does, what Voxtype does about it,
how to verify each piece, and how to turn each piece off.

Applies to the Lenovo RTX Spark machines (Pro 9 / Yoga Pro 9 15N1X11, types
83SS / 83SR) and anything else with an NVIDIA N1X SoC and a Cirrus Logic
CS42L43 SoundWire codec. Measured on an 83SS, Windows 11 build 28000,
December 2026.

## What the hardware does

| Fact | Measured | Consequence |
| --- | --- | --- |
| The mic DSP powers down about 13 s after the last capture stream closes | NVIDIA System log: `D0 Exit` ≈ 13 s after `Stream Stop` | A stream opened per recording always meets a sleeping DSP |
| `IAudioClient::Initialize` blocks while the DSP boots | 1150–1333 ms (plus `IsFormat` 150–370 ms, `Start` 60 ms) | With a stream per recording, the first 1.6–2.4 s of every dictation is lost |
| The endpoint only works in shared mode | every format, including the mix format, rejected in exclusive mode with `AUDCLNT_E_UNSUPPORTED_FORMAT` | audiodg is always in the path; no bypass |
| The capture endpoint can wedge after DSP power-cycles | stream opens, zero frames delivered, until Audiosrv is restarted | Every recording ends in "No audio was captured"; restarting Voxtype does not help |
| The DSP stalls under memory pressure | 20–56 ms period gaps when many threads allocate at once (loading a large model, starting a VM) — [NVIDIA forum 392216](https://forums.developer.nvidia.com/t/392216), [392720](https://forums.developer.nvidia.com/t/392720) | Clicks in recordings while a model loads; open at NVIDIA and Microsoft (Feedback Hub `aka.ms/AA14mv1z`) |

Driver set this was measured against: NVIDIA `nvadsp` 2.33.0.0,
`nvasd` 2.34.1.1, SoundWire controller 2.23.1.1, Cirrus CS42L43
1.0.755.1740 — the Lenovo package. NVIDIA's generic 2.51/2.53 pack lists
these machines' hardware ID but is reported to leave them with no audio at
all ([392720](https://forums.developer.nvidia.com/t/392720)); stay on the
Lenovo package and take updates through Lenovo Vantage.

## What Voxtype does about it

### 1. Warm capture — `audio.warm_capture`

One input stream, opened at daemon start and kept open for the daemon's
life. A hotkey press flips it from "idle" to "recording"; no `Initialize`
runs on key-down. `audio.pre_roll_ms` is a ring of the last N milliseconds
that gets prepended to each recording, so words begun just before the press
are kept.

```toml
[audio]
warm_capture = true
pre_roll_ms = 200
```

Verified: key-down to `Recording started` in ~50 ms; a 3.0 s hold yields
`Transcribing 3.2s of audio` (the cold path yielded 1.0 s), identical after
20 s idle; the System log shows one DSP boot at daemon start and no
`D0 Entry` cycles afterwards.

Costs: the mic shows as in use the whole time the daemon runs; the DSP
stays powered; a default-device change needs a daemon restart (the stream
is keyed on device and sample rate, and is rebuilt when the *config*
changes). If the warm stream cannot be built, the daemon logs
`Warm capture unavailable (...)` and falls back to the per-recording path;
a stream that dies logs `warm capture is now dead` and is rebuilt on the
next press.

### 2. Silence gate — `[vad]`

Whisper transcribes pure silence into text ("Thank you.", "you."). The
energy VAD runs before transcription and discards a recording with no
speech, so a silent hold types nothing and plays the cancel sound instead.

```toml
[vad]
enabled = true
backend = "energy"      # explicit: "auto" would try the Silero model first
threshold = 0.5         # 0.0 very sensitive .. 1.0 loud speech only
min_speech_duration_ms = 100
```

Log line for a discarded recording: `No speech detected (0.00s above
threshold, 0.0% of the recording, avg rms 0.0000); discarding the recording`.

### 3. Self-heal — `audio.mic_autofix`

A wedged mic looks like a run of recordings that were held long enough to
be speech but came back silent (gate discard, or `EmptyRecording`). After
`mic_autofix_strikes` of those in a row, the daemon restarts the Windows
audio service, which is the only thing that clears the wedge. The daemon
runs unelevated, so it triggers the `VoxTypeFixAudio` scheduled task
(`schtasks /Run`, no window); that task runs `vt_fix_audio.vbs` →
`vt_fix_audio.ps1` with highest privileges: `Stop-Service Audiosrv -Force`,
start it, start `AudioEndpointBuilder`. Four seconds later the daemon drops
the warm stream so the next recording reopens the device against the new
audiodg.

```toml
[audio]
mic_autofix = true
mic_autofix_strikes = 3   # each held at least 1 s; a tap never counts
```

Any successful transcription resets the count. The same action is on the
notification-area menu as **Fix microphone (restart audio service)**.

Logs: `Microphone appears wedged (3 silent recordings in a row); restarting
the Windows audio service through the VoxTypeFixAudio task`, then `Audio
service restart requested; the next dictation should capture normally`, then
`Warm capture stream dropped after the audio service restart`. The script
appends two lines to `%SystemDrive%\tmp\voxtype\fix_audio.log` per run.

If the task is missing: `The VoxTypeFixAudio task did not run ... Register
it with installer/windows/setup_tasks.ps1 (run once, elevated)`.

### 4. Watchdog — `VoxTypeWatchdog` task

The daemon writes `stopped_by_user` in its runtime directory
(`%SystemDrive%\tmp\voxtype`) when it stops because it was asked to (menu
**Quit**, Ctrl+C), and removes it when it starts. Every five minutes
`vt_watchdog.vbs` checks the runtime `pid` against a live `voxtype.exe`; if
the daemon is gone and the marker is absent (a crash, a Task Manager kill),
it runs the logon task `\VoxType` and appends a line to
`watchdog.log`. A quit stays quit until the next sign-in.

To keep the daemon down on purpose, create the marker yourself:
`echo quit > C:\tmp\voxtype\stopped_by_user`.

## Registering the tasks

The installer ships the scripts and offers **Register the microphone
self-heal and daemon watchdog tasks** as a post-install step. It is the only
part of the install that needs administrator consent (one UAC prompt); the
rest is per-user. Without the tasks, everything else works — the daemon
just logs the "did not run" line instead of restarting the audio service.

By hand, elevated, once:

```
powershell -NoProfile -ExecutionPolicy Bypass -File "%LOCALAPPDATA%\Programs\Voxtype\setup_tasks.ps1"
```

| Task | Runs as | Trigger | Action |
| --- | --- | --- | --- |
| `VoxTypeFixAudio` | you, highest privileges | on demand only | `wscript //B //Nologo vt_fix_audio.vbs` |
| `VoxTypeWatchdog` | you, limited | every 5 minutes | `wscript //B //Nologo vt_watchdog.vbs` |

Uninstall removes `VoxTypeWatchdog`. `VoxTypeFixAudio` was registered
elevated, so remove it with an elevated
`Unregister-ScheduledTask VoxTypeFixAudio` (left in place it simply fails,
since its script is gone).

## Verifying a change to the capture path

1. `cargo check --release --target aarch64-pc-windows-msvc --bin voxtype`
   (type errors in about a minute), then the release build (≈7 min warm).
2. Deploy **binary first, config second**: back up `voxtype.exe` and
   `config.toml`; `taskkill /F` the daemon and the orphaned
   `voxtype-osd-win.exe`; copy the new exe into
   `%LOCALAPPDATA%\Programs\Voxtype`; add any new config keys; `schtasks
   /Run /TN \VoxType`. An older binary that meets unknown keys falls back
   to defaults — a different hotkey and engine.
3. Confirm in `C:\tmp\voxtype\daemon.log`: `Hotkey: COPILOT` (config read),
   `Warm capture: keeping audio device open: …`, a fresh OSD child process.
4. Hold test — `scripts` in the Hermes skill, or any synthetic
   LWin+LShift+F23 chord: an N-second hold must log `Transcribing ≈ N +
   pre_roll s`. Compare against hold length, not against `Recording
   stopped (Ns)`, which is wall-clock from after the stream is built.
5. DSP timeline: filter the System log for `NVIDIA*` providers. Healthy
   warm capture shows one `Stream Start` at daemon start and nothing since;
   a `D0 Entry` / `DSP Boot Ready` pair per recording means the stream is
   being reopened each time.
