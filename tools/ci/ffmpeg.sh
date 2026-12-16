#!/usr/bin/env bash
# Install the ffmpeg the test fixtures are made with, for CI. One pinned build: an upgrade is a change here, never a surprise.
#
#   tools/ci/ffmpeg.sh <dir>        puts ffmpeg and ffprobe in <dir>/bin, and on the PATH of the job's later steps
#
# Why not Ubuntu's: it has no AV1 encoder. tools/gen-fixtures.sh needs libsvtav1, libx264, libx265, libvpx-vp9 and libopus in one build.
# The builds are https://github.com/FFmpeg-Builds/FFmpeg-Builds (GPL-3.0 binaries, run as a subprocess in CI only, never shipped). They
# keep the last build of each month for two years, so pin one of those: this one goes away at the end of November 2028.
set -euo pipefail

tag=autobuild-2026-11-30-12-45
file=ffmpeg-n8.1.3-1018-g945159fc5b-linux64-gpl-8.1.tar.xz
sha256=3bd3f0fbc19de29dc1ab395ca8539cd4f202d6a95be6a7ff7a8e2ddb966f92da

dir="${1:?usage: ffmpeg.sh <dir>}"
mkdir -p "$dir"
curl -sSfL --retry 3 -o "$dir/$file" "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/$tag/$file"
echo "$sha256  $dir/$file" | sha256sum -c -
tar -xJf "$dir/$file" -C "$dir" --strip-components=1
encoders="$("$dir/bin/ffmpeg" -hide_banner -encoders)"
for e in libsvtav1 libx264 libx265 libvpx-vp9 libopus; do
  grep -qw -- "$e" <<<"$encoders" || { echo "::error::$file has no $e encoder"; exit 1; }
done
if [[ -n "${GITHUB_PATH:-}" ]]; then (cd "$dir/bin" && pwd) >>"$GITHUB_PATH"; fi
"$dir/bin/ffmpeg" -version | sed -n 1p
