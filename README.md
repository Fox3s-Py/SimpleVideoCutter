# SimpleVideoCutter

Личный видеоредактор для нарезки игровых откатов и записей созвонов. Rust, FFmpeg, Windows 10/11.

## Запуск
Скачай архив со страницы [релизов](https://github.com/Fox3s-Py/SimpleVideoCutter/releases/latest), распакуй папку целиком и
запусти `SimpleVideoCutter.exe`. Установка не нужна. Файлы DLL рядом с программой обязательны: это FFmpeg.

При первом запуске Windows может предупредить о неизвестном издателе: у программы нет платной цифровой подписи.
Нажми «Подробнее», затем «Выполнить в любом случае».

## Что умеет
- Открывает MP4, MKV, MOV, WebM, TS и другие форматы, H.264, HEVC, AV1, записи до 24 часов.
- Просмотр по кадрам, точный переход, метки, отрезок I-O.
- Нарезка с привычными по Premiere клавишами, полный список по F1.
- Микшер: громкость, баланс, M/S, индикаторы, до 8 дорожек. Каждая звуковая дорожка файла ложится на свою.
- Очистка звука: шумоподавление (RNNoise), тишина между фразами, гул 50 Гц, срез низких, выравнивание громкости.
- Экспорт: H.264, H.265, AV1, подгонка под размер для Discord, отдельно звук в MP3, WAV, M4A, FLAC, OPUS.

## Сборка
Нужны Rust (`x86_64-pc-windows-gnu`) и две распакованные папки в `third_party`:
- `third_party/ffmpeg` - `ffmpeg-n8.1-latest-win64-gpl-shared-8.1.zip` из BtbN/FFmpeg-Builds;
- `third_party/llvm-mingw` - `llvm-mingw-...-ucrt-x86_64.zip` из mstorsjo/llvm-mingw.

Пути в `.cargo/config.toml` полные, при переносе проекта их надо поправить.

    powershell -ExecutionPolicy Bypass -File tools/dist.ps1

собирает готовую папку `dist/SimpleVideoCutter` и архив для релиза. Тесты: `cargo test`.

## Устройство
- `crates/ff-sys` - привязки к FFmpeg 8.1.
- `crates/engine` - чтение файлов, монтажная модель, звук, плеер, экспорт. Об интерфейсе не знает.
- `crates/app` - окно программы на egui. Правила вида - в `DESIGN.md`.
- `crates/engine/examples` - замеры: `bench` (открытие и прыжки по файлу), `stall` (воспроизведение при занятом диске), `check24` (сверка кадров экспорта с исходником).
- `tools/robot.sh` - прогон программы по сценарию со снимками экрана (сборка: `cargo build --profile robot --features robot -p simple-video-cutter`).

FFmpeg собран с x264 и x265, поэтому готовая папка распространяется на условиях GPL.
