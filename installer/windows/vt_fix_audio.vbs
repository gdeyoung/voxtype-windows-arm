' Hidden launcher for vt_fix_audio.ps1: the action of the VoxTypeFixAudio
' scheduled task. wscript has no console, and powershell is started with
' window style 0, so a self-heal restart never flashes a window.
Option Explicit
Dim sh, fso, dir
Set sh = CreateObject("WScript.Shell")
Set fso = CreateObject("Scripting.FileSystemObject")
dir = fso.GetParentFolderName(WScript.ScriptFullName)
sh.Run "powershell.exe -NoProfile -ExecutionPolicy Bypass -File """ & dir & "\vt_fix_audio.ps1""", 0, False
