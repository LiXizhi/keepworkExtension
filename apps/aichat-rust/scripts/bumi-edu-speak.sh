#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 2 || -z "${2//[[:space:]]/}" ]]; then
  printf 'Usage: bash %s <built Noetix Bumi SDK directory> <text>\n' "$0" >&2
  exit 2
fi

sdk_dir=$1
if [[ ! -f "$sdk_dir/examples/py/test_media.py" || ! -d "$sdk_dir/build" ]]; then
  printf 'Build the official Noetix Bumi SDK first, then pass its root directory.\n' >&2
  exit 2
fi
for dependency in espeak-ng ffmpeg python3; do
  if ! command -v "$dependency" >/dev/null; then
    printf 'Required command is missing: %s\n' "$dependency" >&2
    exit 2
  fi
done

temp_dir=$(mktemp -d)
trap 'rm -f -- "$temp_dir/raw.wav" "$temp_dir/speaker.wav"; rmdir -- "$temp_dir"' EXIT

printf '%s\n' "$2" | espeak-ng -v "${BUMI_TTS_VOICE:-cmn}" -b 1 --stdin -w "$temp_dir/raw.wav"
ffmpeg -nostdin -hide_banner -loglevel error -i "$temp_dir/raw.wav" \
  -ac 2 -ar 16000 -c:a pcm_s16le "$temp_dir/speaker.wav"

cd -- "$sdk_dir"
python3 examples/py/test_media.py external_audio_playback "$temp_dir/speaker.wav"
printf 'SDK playback command returned. Confirm audio at the robot speaker.\n'
