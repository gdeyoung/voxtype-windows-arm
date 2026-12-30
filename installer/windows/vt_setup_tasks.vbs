' Elevation wrapper for setup_tasks.ps1: the installer's post-install step
' ( voxtype.iss [Run] ). Registers the microphone self-heal and daemon
' watchdog tasks through a UAC prompt, with no window, and does not wait.
' Result: setup_tasks.result.txt next to this file.
Option Explicit
Dim sh, fso, dir
Set sh = CreateObject("WScript.Shell")
Set fso = CreateObject("Scripting.FileSystemObject")
dir = fso.GetParentFolderName(WScript.ScriptFullName)
sh.ShellExecute "powershell.exe", _
    "-NoProfile -ExecutionPolicy Bypass -File """ & dir & "\setup_tasks.ps1""", _
    dir, "runas", 0
