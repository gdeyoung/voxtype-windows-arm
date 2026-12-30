# Restart the Windows audio service to unwedge a microphone that stopped
# delivering audio.
#
# Why: on the Lenovo RTX Spark the CS42L43 SoundWire mic array hangs behind
# an NVIDIA ACX driver bug. Once its DSP has power-cycled a few times the
# capture endpoint accepts a stream but delivers no frames; every recording
# comes back empty. Restarting Audiosrv rebuilds audiodg and the endpoint,
# which clears it. Nothing else does (restarting voxtype does not).
#
# Run elevated. Nothing launches this file directly:
#   - the daemon, after `audio.mic_autofix_strikes` silent recordings in a
#     row or from the tray menu, runs the `VoxTypeFixAudio` task
#     (schtasks /Run works unelevated for a task of your own);
#   - that task runs vt_fix_audio.vbs, which runs this file with no window.
# Log: %SystemDrive%\tmp\voxtype\fix_audio.log (append, two lines per run).
$ErrorActionPreference = 'Continue'

$dir = Join-Path $env:SystemDrive 'tmp\voxtype'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$log = Join-Path $dir 'fix_audio.log'
function Audiodg {
    $p = Get-Process audiodg -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($p) { $p.Id } else { 'none' }
}

$lines = @(
    "{0} before: Audiosrv={1} AudioEndpointBuilder={2} audiodg={3}" -f `
        (Get-Date -Format s), (Get-Service Audiosrv).Status, (Get-Service AudioEndpointBuilder).Status, (Audiodg)
)
try {
    Stop-Service Audiosrv -Force -ErrorAction Stop
    $lines += "stopped Audiosrv (and dependents)"
} catch {
    $lines += "stop Audiosrv ERR: $($_.Exception.Message)"
}
Start-Sleep -Milliseconds 800
try {
    Start-Service Audiosrv -ErrorAction Stop
    $lines += "started Audiosrv"
} catch {
    $lines += "start Audiosrv ERR: $($_.Exception.Message)"
}
try {
    Start-Service AudioEndpointBuilder -ErrorAction Stop
    $lines += "started AudioEndpointBuilder"
} catch {
    $lines += "start AudioEndpointBuilder ERR: $($_.Exception.Message)"
}
Start-Sleep -Seconds 2
$lines += (
    "{0} after:  Audiosrv={1} AudioEndpointBuilder={2} audiodg={3}" -f `
        (Get-Date -Format s), (Get-Service Audiosrv).Status, (Get-Service AudioEndpointBuilder).Status, (Audiodg)
)
$lines | Out-File -FilePath $log -Append -Encoding utf8
