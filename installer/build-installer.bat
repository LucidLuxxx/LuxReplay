@echo off
rem Builds LuxReplay and wraps it in an installer:  dist\LuxReplay-Setup-<version>.exe
rem Needs everything build.bat needs, plus Inno Setup (free): https://jrsoftware.org/isdl.php
setlocal
set "LUXREPLAY_NOPAUSE=1"

call :main
set "RC=%errorlevel%"

echo.
if "%RC%"=="0" (echo Finished.) else (echo Something went wrong - read the messages above.)
rem Opened by double-clicking? Then keep the window open so the messages can be read.
echo %cmdcmdline% | "%SystemRoot%\System32\find.exe" /i "/c" >nul && pause
exit /b %RC%

:main
rem --- find the Inno Setup compiler (newest installed version wins) ---
set "ISCC="
for /d %%D in ("%ProgramFiles(x86)%\Inno Setup*" "%ProgramFiles%\Inno Setup*" "%LOCALAPPDATA%\Programs\Inno Setup*") do (
    if exist "%%~D\ISCC.exe" set "ISCC=%%~D\ISCC.exe"
)
if not defined ISCC (
    for /f "delims=" %%I in ('where ISCC 2^>nul') do if not defined ISCC set "ISCC=%%I"
)
if not defined ISCC (
    echo Inno Setup was not found. Install it from https://jrsoftware.org/isdl.php and run this again.
    exit /b 1
)
echo Using Inno Setup: %ISCC%

rem --- version = the first line in Cargo.toml that starts with: version = "x.y.z" ---
set "VER="
for /f "tokens=2 delims==" %%V in ('findstr /b /c:"version = " "%~dp0..\Cargo.toml"') do if not defined VER set "VER=%%V"
set "VER=%VER: =%"
set "VER=%VER:"=%"
if not defined VER (
    echo Could not read the version from Cargo.toml.
    exit /b 1
)

echo.
echo [1/4] Building LuxReplay %VER% - the first build takes a few minutes ...
call "%~dp0..\build.bat"
if errorlevel 1 exit /b 1
if not exist "%~dp0..\target\release\LuxReplay.exe" (
    echo The build finished but target\release\LuxReplay.exe is missing.
    exit /b 1
)

echo.
echo [2/4] Creating the installer ...
"%ISCC%" /DAppVersion=%VER% "%~dp0LuxReplay.iss"
if errorlevel 1 (
    echo Installer build failed.
    exit /b 1
)

echo.
echo [3/4] Creating the portable zip ...
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0..\tools\make-portable.ps1" -Version %VER%
if errorlevel 1 (
    echo Creating the portable zip failed.
    exit /b 1
)

echo.
echo [4/4] Done. Both downloads are in the dist folder:
echo     %~dp0..\dist\LuxReplay-Setup-%VER%.exe
echo     %~dp0..\dist\LuxReplay-Portable-%VER%.zip
echo.
echo SHA-256 checksums for the release notes:
certutil -hashfile "%~dp0..\dist\LuxReplay-Setup-%VER%.exe" SHA256
certutil -hashfile "%~dp0..\dist\LuxReplay-Portable-%VER%.zip" SHA256
exit /b 0
