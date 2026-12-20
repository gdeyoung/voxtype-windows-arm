@echo off
REM Build the Windows-on-ARM64 release binaries.
REM
REM Produces, in target\aarch64-pc-windows-msvc\release:
REM   voxtype.exe             the daemon
REM   voxtype-osd-win.exe     the on-screen display
REM   voxtype-settings-win.exe the settings GUI
REM
REM The `ring` crate needs a C compiler for the ARM64 target. Visual Studio's
REM Build Tools ship one at VC\Tools\Llvm\ARM64\bin\clang.exe, so point the
REM cc crate at it. Without this the build fails with "No suitable compiler
REM found for the aarch64-pc-windows-msvc target".

setlocal
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvarsall.bat" arm64 || exit /b 1

set "CC_aarch64_pc_windows_msvc=C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\Llvm\ARM64\bin\clang.exe"
set "CXX_aarch64_pc_windows_msvc=C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\Llvm\ARM64\bin\clang++.exe"

REM A large stack: the daemon's transcription path is deep.
set RUST_MIN_STACK=33554432

cargo build --release --target aarch64-pc-windows-msvc ^
  --bin voxtype ^
  --bin voxtype-osd-win ^
  --bin voxtype-settings-win || exit /b 1

echo.
echo Release binaries are in target\aarch64-pc-windows-msvc\release
endlocal
