' Elevation wrapper for setup_tasks.ps1: the installer's post-install step
' ( voxtype.iss [Run] ). Registers the microphone self-heal and daemon
' watchdog tasks through a UAC prompt, with no window, and does not wait.
' Result: setup_tasks.result.txt next to this file -- written by the script
' on success, or here when the prompt could not be raised or was declined.
Option Explicit
Dim app, fso, dir, ts
' ShellExecute is a Shell.Application method. WScript.Shell has none, and
' the installer runs this file with wscript //B, which hides a runtime
' error -- so the wrong object here fails silently (0.1.1 did).
Set app = CreateObject("Shell.Application")
Set fso = CreateObject("Scripting.FileSystemObject")
dir = fso.GetParentFolderName(WScript.ScriptFullName)
On Error Resume Next
app.ShellExecute "powershell.exe", _
    "-NoProfile -ExecutionPolicy Bypass -File """ & dir & "\setup_tasks.ps1""", _
    dir, "runas", 0
If Err.Number <> 0 Then
    Set ts = fso.CreateTextFile(dir & "\setup_tasks.result.txt", True)
    ts.WriteLine "ERROR: setup_tasks.ps1 was not started (0x" & Hex(Err.Number) & " " & Err.Description & ")"
    ts.Close
End If
