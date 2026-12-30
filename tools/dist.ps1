# Собирает готовую к запуску папку dist\SimpleVideoCutter.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    # Пути этого компьютера внутри программы не нужны: заменяем их на нейтральные.
    $map = "target.x86_64-pc-windows-gnu.rustflags=['--remap-path-prefix=$env:USERPROFILE=~', '--remap-path-prefix=$root=.']"
    cargo build --release -p simple-video-cutter --config $map
    if ($LASTEXITCODE -ne 0) { throw 'Сборка не удалась' }
    $out = Join-Path $root 'dist\SimpleVideoCutter'
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item "$root\target\release\SimpleVideoCutter.exe" $out -Force
    foreach ($d in 'avcodec-62', 'avformat-62', 'avutil-60', 'swresample-6', 'swscale-9') { Copy-Item "$root\third_party\ffmpeg\bin\$d.dll" $out -Force }
    Copy-Item "$root\third_party\ffmpeg\LICENSE.txt" "$out\FFmpeg-LICENSE.txt" -Force

    # Кто что написал и на каких условиях: без этого раздавать сборку нельзя.
    $ver = ((& "$root\third_party\ffmpeg\bin\ffmpeg.exe" -version) | Select-Object -First 1) -replace ' Copyright.*', ''
    $meta = (cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-gnu | Out-String | ConvertFrom-Json)
    $used = $meta.resolve.nodes | ForEach-Object id
    $libs = $meta.packages | Where-Object { $_.source -and $used -contains $_.id } | Sort-Object name | ForEach-Object { '{0} {1} | {2} | {3}' -f $_.name, $_.version, $_.license, $_.repository }
    $text = @(
        'SimpleVideoCutter', 'Исходный код: https://github.com/Fox3s-Py/SimpleVideoCutter', '',
        'Сборка включает FFmpeg с x264 и x265 и поэтому распространяется на условиях GNU GPL 3, текст в FFmpeg-LICENSE.txt.',
        "FFmpeg: $ver", 'Исходный код FFmpeg: https://git.ffmpeg.org/ffmpeg.git', 'Сценарии сборки FFmpeg и его библиотек: https://github.com/BtbN/FFmpeg-Builds', '',
        'Библиотеки Rust внутри программы (название | лицензия | исходный код):') + $libs
    [IO.File]::WriteAllLines("$out\LICENSES.txt", $text, (New-Object Text.UTF8Encoding $true))
    [IO.File]::WriteAllLines("$out\README.txt", @(
        'SimpleVideoCutter - простой видеоредактор для Windows 10 и 11.', '',
        '1. Распакуй папку целиком: программе нужны DLL рядом с ней.', '2. Запусти SimpleVideoCutter.exe и перетащи в окно видео.', '3. Горячие клавиши открываются по F1.', '',
        'При первом запуске Windows может показать синее окно «Система Windows защитила ваш компьютер»: у программы нет платной', 'цифровой подписи. Нажми «Подробнее», затем «Выполнить в любом случае».'), (New-Object Text.UTF8Encoding $true))

    $n = ($meta.packages | Where-Object name -eq 'simple-video-cutter').version
    $zip = "$root\dist\SimpleVideoCutter-$n-windows-x64.zip"
    if (Test-Path $zip) { Remove-Item $zip -Force }
    # Имена файлов только латиницей: кириллицу в архивах Windows распаковывает как попало.
    & "$env:SystemRoot\System32\tar.exe" -a -c -f $zip -C "$root\dist" SimpleVideoCutter
    if ($LASTEXITCODE -ne 0) { throw 'Не удалось собрать архив' }
    'Архив: {0}, {1:N1} MB' -f (Split-Path $zip -Leaf), ((Get-Item $zip).Length / 1MB)
    '{0:N0} MB' -f ((Get-ChildItem $out | Measure-Object Length -Sum).Sum / 1MB)
} finally { Pop-Location }
