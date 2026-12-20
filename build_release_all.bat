@echo off
REM Build the Windows-on-ARM64 release: binaries plus the installer.
REM
REM Usage:
REM     build_release_win.bat          build binaries and the installer
REM     build_release_win.bat --skip   build binaries only
REM
REM Requires:
REM   - Visual Studio 2022 Build Tools with the ARM64 C++ toolset
REM   - Inno Setup 6 (winget install JRSoftware.InnoSetup)
REM   - Rust with the aarch64-pc-windows-msvc target
REM     (rustup target add aarch64-pc-windows-msvc)

setlocal
cd /d "%~dp0"

set "SKIP_INSTALLER=0"
if /I "%~1"=="--skip" set "SKIP_INSTALLER=1"

echo === Building release binaries ===
call build_release_win.bat || exit /b 1

if "%SKIP_INSTALLER%"=="1" goto :done

echo.
echo === Building installer ===
set "ISCC=%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe"
if not exist "%ISCC%" (
  echo Inno Setup not found at "%ISCC%".
  echo Install it with: winget install JRSoftware.InnoSetup
  exit /b 1
)

"%ISCC%" installer\voxtype.iss || exit /b 1

echo.
echo Installer: installer\output\Voxtype-0.1.0-arm64-setup.exe

:done
endlocal
