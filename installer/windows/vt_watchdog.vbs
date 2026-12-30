' VoxTypeWatchdog: brings the daemon back when it is not running and the
' user did not quit it. The action of the VoxTypeWatchdog scheduled task
' (every 5 minutes, registered by setup_tasks.ps1).
'
' "Not running" = no live voxtype.exe with the PID the daemon wrote to
' %SystemDrive%\tmp\voxtype\pid (a stale PID is not enough: PIDs get reused).
' "Quit" = the daemon wrote stopped_by_user on its way out, which only a
' deliberate stop does; a crash or a Task Manager kill never reaches it.
' The marker is removed the next time the daemon starts.
Option Explicit
Const TASK = "\VoxType"
Dim sh, fso, rt, pidFile, marker, logFile, pid, wmi, procs
Set sh = CreateObject("WScript.Shell")
Set fso = CreateObject("Scripting.FileSystemObject")
rt = sh.Environment("PROCESS")("SystemDrive") & "\tmp\voxtype"
pidFile = rt & "\pid"
marker = rt & "\stopped_by_user"
logFile = rt & "\watchdog.log"

If fso.FileExists(marker) Then WScript.Quit 0

If fso.FileExists(pidFile) Then
    pid = Trim(fso.OpenTextFile(pidFile).ReadAll)
    If IsNumeric(pid) And Len(pid) > 0 Then
        Set wmi = GetObject("winmgmts:\\.\root\cimv2")
        Set procs = wmi.ExecQuery("SELECT ProcessId FROM Win32_Process WHERE ProcessId=" & CLng(pid) & " AND Name='voxtype.exe'")
        If procs.Count > 0 Then WScript.Quit 0
    End If
End If

' Not running and not quit by the user: start it the way logon does.
' First reap the overlay: the daemon spawns voxtype-osd-win.exe and stops
' it on a clean exit, so with the daemon gone every copy is an orphan, and
' a restart would otherwise add one more.
On Error Resume Next
For Each p In GetObject("winmgmts:\\.\root\cimv2").ExecQuery("SELECT * FROM Win32_Process WHERE Name='voxtype-osd-win.exe'")
    p.Terminate 0
Next
On Error GoTo 0

' Same start the logon trigger performs: the task runs the hidden-console
' launcher for "voxtype.exe daemon".
sh.Run "schtasks.exe /Run /TN " & Chr(34) & TASK & Chr(34), 0, False
On Error Resume Next
fso.OpenTextFile(logFile, 8, True).WriteLine FormatDateTime(Now, vbGeneralDate) & " daemon not running and not quit; ran " & TASK
