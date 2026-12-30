#!/bin/bash
# Прогон по сценарию: tools/robot.sh сценарий [файлы...]. Снимки и журнал - в папке VC_OUT.
# Сборка: cargo build --profile robot --features robot -p simple-video-cutter
cd "$(dirname "$0")/.." || exit 1
OUT=${VC_OUT:?}; rm -f "$OUT"/*.ppm "$OUT/robot.log"
export VC_SCRIPT="$1" VC_LOG="$OUT/robot.log" VC_SIZE=${VC_SIZE:-1600x960} LOCALAPPDATA="$OUT/appdata"; shift
mkdir -p "$OUT/appdata"
timeout "${VC_TIME:-60}" ./target/robot/SimpleVideoCutter.exe "$@"; echo "код выхода $?"
for f in "$OUT"/*.ppm; do [ -e "$f" ] && ./third_party/ffmpeg/bin/ffmpeg.exe -v error -y -i "$f" "${f%.ppm}.png" && rm "$f"; done
cat "$OUT/robot.log" 2>/dev/null
