# Downloads the FFmpeg libraries LuxReplay is built against into third_party\ffmpeg.
# The version and its SHA-256 are pinned, so every build uses exactly the same files.
# build.bat runs this automatically when the folder is missing.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue' # the progress bar makes Windows PowerShell downloads crawl

$Version = '9.1'
$Name    = "ffmpeg-$Version-full_build-shared"
$Url     = "https://github.com/GyanD/codexffmpeg/releases/download/$Version/$Name.zip"
$Sha256  = 'd010a19b78d5eae62dca8d4c7f195acd56dae8ed6fb85f72821edd9437da2898'

$root  = Split-Path -Parent $PSScriptRoot
$dest  = Join-Path $root 'third_party\ffmpeg'
$stamp = Join-Path $dest 'VERSION.txt'
if ((Test-Path $stamp) -and ((Get-Content $stamp -TotalCount 1) -eq $Version)) {
    Write-Host "FFmpeg $Version is already in third_party\ffmpeg"
    exit 0
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("luxreplay-ffmpeg-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $tmp | Out-Null
try {
    $zip = Join-Path $tmp 'ffmpeg.zip'
    Write-Host "Downloading FFmpeg $Version (about 100 MB) ..."
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $zip
    $got = (Get-FileHash -Algorithm SHA256 $zip).Hash
    if ($got -ne $Sha256) { throw "Checksum mismatch: expected $Sha256, got $got" }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, (Join-Path $tmp 'x'))
    $src = Join-Path $tmp "x\$Name"

    # Only what LuxReplay needs: headers, four DLLs and the licence.
    foreach ($d in 'include', 'bin') { New-Item -ItemType Directory -Force (Join-Path $dest $d) | Out-Null }
    foreach ($m in 'avcodec', 'avformat', 'avutil', 'swresample') {
        Copy-Item -Recurse -Force (Join-Path $src "include\lib$m") (Join-Path $dest 'include')
        Copy-Item -Force (Join-Path $src "bin\$m-*.dll") (Join-Path $dest 'bin')
    }
    Copy-Item -Force (Join-Path $src 'LICENSE') (Join-Path $dest 'LICENSE.txt')
    # ffmpeg/ffprobe are only used by the tests (to check that saved clips really decode)
    New-Item -ItemType Directory -Force (Join-Path $dest 'tools') | Out-Null
    Copy-Item -Force (Join-Path $src 'bin\*') (Join-Path $dest 'tools')
    Set-Content -Path $stamp -Value $Version -Encoding ascii
    Write-Host "FFmpeg $Version is ready in third_party\ffmpeg"
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
