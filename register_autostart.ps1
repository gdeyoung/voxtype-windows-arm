# Register voxtype as a logon Task (autostart at boot)
# Run from an ELEVATED PowerShell window (admin).

$taskName = "VoxType"
$exePath = "C:\Users\gregd\AI\voxtype\target\aarch64-pc-windows-msvc\release\voxtype.exe"

# Remove existing task if present
Unregister-ScheduledTask -TaskName $taskName -Confirm:$false -ErrorAction SilentlyContinue

# Create the action (run voxtype.exe)
$action = New-ScheduledTaskAction -Execute $exePath

# Trigger: at logon (for the current user)
$trigger = New-ScheduledTaskTrigger -AtLogOn -User "gregd"

# Settings: start only if on AC power is NOT set (laptop should run on battery too)
# Allow start on demand; don't stop if on battery
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries

# Register the task
Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Settings $settings -User "gregd" -Force

Write-Host "Task '$taskName' registered. voxtype will start at logon."
Write-Host "Test now:  Start-ScheduledTask -TaskName $taskName"
Write-Host "Check:     Get-ScheduledTask -TaskName $taskName"
