# Register the two Voxtype scheduled tasks. Run once, elevated, after the
# files are in place (the installer offers this as a post-install step):
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File setup_tasks.ps1
#
#   VoxTypeFixAudio   on demand only, highest privileges: restarts the
#                     Windows audio service to unwedge the microphone
#                     (vt_fix_audio.vbs -> vt_fix_audio.ps1). The daemon
#                     runs it unelevated with `schtasks /Run` after
#                     `audio.mic_autofix_strikes` silent recordings, or from
#                     "Fix microphone" in the notification-area menu.
#   VoxTypeWatchdog   every 5 minutes, as the signed-in user: relaunches the
#                     daemon when it is not running and was not quit
#                     (vt_watchdog.vbs).
#
# Both run wscript with //B //Nologo so no window appears. Re-running is
# idempotent. Writes a one-line result next to this script for the caller.
param([string]$ResultPath = (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'setup_tasks.result.txt'))

$ErrorActionPreference = 'Stop'
# Anything that fails must reach the caller, who cannot see this window.
trap {
    @("ERROR: $($_.Exception.Message)") | Out-File -FilePath $ResultPath -Encoding utf8
    exit 1
}
$dir = Split-Path -Parent $MyInvocation.MyCommand.Path
$user = "$env:USERDOMAIN\$env:USERNAME"
$result = @()

# --- VoxTypeFixAudio: elevated, on demand -----------------------------------
$fixAction = New-ScheduledTaskAction -Execute 'wscript.exe' `
    -Argument ('//B //Nologo "{0}\vt_fix_audio.vbs"' -f $dir)
$fixPrincipal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
$fixSettings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
    -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Minutes 2)
Register-ScheduledTask -TaskName 'VoxTypeFixAudio' -Action $fixAction -Principal $fixPrincipal `
    -Settings $fixSettings -Description 'Voxtype: restart the Windows audio service to unwedge the microphone.' -Force | Out-Null
$result += "VoxTypeFixAudio registered (highest privileges, on demand) for $user"

# --- VoxTypeWatchdog: user level, every 5 minutes ---------------------------
$dogAction = New-ScheduledTaskAction -Execute 'wscript.exe' `
    -Argument ('//B //Nologo "{0}\vt_watchdog.vbs"' -f $dir)
$dogTrigger = New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(1) `
    -RepetitionInterval (New-TimeSpan -Minutes 5)
$dogPrincipal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
$dogSettings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
    -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Minutes 1)
Register-ScheduledTask -TaskName 'VoxTypeWatchdog' -Action $dogAction -Trigger $dogTrigger `
    -Principal $dogPrincipal -Settings $dogSettings `
    -Description 'Voxtype: relaunch the daemon when it is not running and was not quit.' -Force | Out-Null
$result += "VoxTypeWatchdog registered (every 5 minutes, $env:USERNAME)"

$result | Out-File -FilePath $ResultPath -Encoding utf8
