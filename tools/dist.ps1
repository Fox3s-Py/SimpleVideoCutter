# Собирает готовую к запуску папку dist\SimpleVideoCutter.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    cargo build --release -p simple-video-cutter
    if ($LASTEXITCODE -ne 0) { throw 'Сборка не удалась' }
    $out = Join-Path $root 'dist\SimpleVideoCutter'
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item "$root\target\release\SimpleVideoCutter.exe" $out -Force
    foreach ($d in 'avcodec-62', 'avformat-62', 'avutil-60', 'swresample-6', 'swscale-9') { Copy-Item "$root\third_party\ffmpeg\bin\$d.dll" $out -Force }
    Copy-Item "$root\third_party\ffmpeg\LICENSE.txt" "$out\FFmpeg-LICENSE.txt" -Force
    '{0:N0} MB' -f ((Get-ChildItem $out | Measure-Object Length -Sum).Sum / 1MB)
} finally { Pop-Location }
