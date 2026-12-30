@echo off
rem Builds the optimised release exe: target\release\LuxReplay.exe
rem Needs Rust (https://rustup.rs) and the "Desktop development with C++" workload from the
rem Visual Studio Build Tools (that also provides the Windows SDK used to embed the icon).
setlocal

call :main
set "RC=%errorlevel%"

echo.
rem Opened by double-clicking? Then keep the window open so the messages can be read.
if not defined LUXREPLAY_NOPAUSE echo %cmdcmdline% | "%SystemRoot%\System32\find.exe" /i "/c" >nul && pause
exit /b %RC%

:main
where cargo >nul 2>nul
if errorlevel 1 (
    echo Rust was not found. Install it from https://rustup.rs and open a new terminal.
    exit /b 1
)
rem Always build the project this file lives in, whatever folder it was started from.
pushd "%~dp0"
rem FFmpeg is downloaded once (pinned version, checksum verified).
powershell -NoProfile -ExecutionPolicy Bypass -File "tools\get-ffmpeg.ps1"
if errorlevel 1 (
    popd
    echo.
    echo Could not get FFmpeg.
    exit /b 1
)
cargo build --release
set "BUILD_RC=%errorlevel%"
popd
if not "%BUILD_RC%"=="0" (
    echo.
    echo Build failed.
    exit /b 1
)
echo.
echo Done: target\release\LuxReplay.exe  (needs the four FFmpeg DLLs next to it)
exit /b 0
