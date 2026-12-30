# Puts LuxReplay.exe, the FFmpeg libraries and the licences into dist\LuxReplay-Portable-<version>.zip
param([Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$tmp  = Join-Path ([IO.Path]::GetTempPath()) ("luxreplay-portable-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $tmp, (Join-Path $root 'dist') | Out-Null
try {
    Copy-Item (Join-Path $root 'target\release\LuxReplay.exe') $tmp
    Copy-Item (Join-Path $root 'third_party\ffmpeg\bin\*.dll') $tmp
    Copy-Item (Join-Path $root 'third_party\ffmpeg\LICENSE.txt') (Join-Path $tmp 'FFmpeg-LICENSE.txt')
    Copy-Item (Join-Path $root 'LICENSE') (Join-Path $tmp 'LICENSE.txt')
    Compress-Archive -Path (Join-Path $tmp '*') -DestinationPath (Join-Path $root "dist\LuxReplay-Portable-$Version.zip") -Force
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
