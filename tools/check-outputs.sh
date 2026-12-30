#!/usr/bin/env bash
# Exercise the choice of sound output on a sound server of its own: PipeWire with null sinks only, so nothing is heard and no hardware or
# running server is touched. The app starts with a chosen device, which is then unplugged and plugged in again while it plays.
#
#   tools/check-outputs.sh <rusty-wave binary> <a media file of 60 s> <empty work folder>
#
# Needs pipewire, pipewire-pulse, wireplumber, pactl, dbus-run-session and xvfb-run.
set -euo pipefail
app=$(realpath "${1:?usage: check-outputs.sh <binary> <media> <folder>}") media=$(realpath "${2:?media file}") dir=$(realpath -m "${3:?work folder}")
if [[ -z "${CHECK_OUTPUTS_INSIDE:-}" ]]; then
  CHECK_OUTPUTS_INSIDE=1 exec env -u DISPLAY -u WAYLAND_DISPLAY -u PULSE_SERVER -u PULSE_RUNTIME_PATH -u PIPEWIRE_REMOTE -u XDG_SESSION_TYPE dbus-run-session -- "$0" "$@"
fi
mkdir -p "$dir"/{run,config/wireplumber/wireplumber.conf.d,state,data}
chmod 700 "$dir/run"
export XDG_RUNTIME_DIR="$dir/run" PIPEWIRE_RUNTIME_DIR="$dir/run"
export XDG_CONFIG_HOME="$dir/config" XDG_STATE_HOME="$dir/state" RVP_NO_OFFERS=1
cat >"$dir/config/wireplumber/wireplumber.conf.d/no-hardware.conf" <<'C'
wireplumber.profiles = {
  main = {
    hardware.audio = disabled
    hardware.bluetooth = disabled
    hardware.video-capture = disabled
  }
}
C
pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; wait 2>/dev/null || true' EXIT
for d in pipewire wireplumber pipewire-pulse; do
  "$d" >"$dir/$d.log" 2>&1 &
  pids+=($!)
done
until_true() { for _ in $(seq 100); do if "$@"; then return 0; fi; sleep 0.1; done; echo "FAILED: $*"; pactl list short sinks; pactl list short sink-inputs; tail -5 "$dir/app.log"; exit 1; }
# The socket first: `pactl`, run before pipewire-pulse has made its folder, makes it itself, and pipewire-pulse then gives up.
until_true test -S "$XDG_RUNTIME_DIR/pulse/native"
until_true pactl info >/dev/null 2>&1
plug() { pactl load-module module-null-sink sink_name="$1" sink_properties="device.description=$1"; }
# The server answers before it can make sinks ("Not supported" until then).
until_true plug speakers >/dev/null 2>&1
pactl set-default-sink speakers
headset=$(plug headset)
! pactl list short sinks | grep -v 'null-sink\|speakers\|headset\|auto_null' || { echo "FAILED: a sink that is not ours"; exit 1; }
# Where the app's sound goes: the name of the sink.
on() { local s; s=$(pactl list short sink-inputs | awk 'NR==1{print $2}'); [[ -n "$s" ]] && [[ "$(pactl list short sinks | awk -v s="$s" '$1==s{print $2}')" == "$1" ]]; }
printf 'pulseaudio:headset' >"$dir/data/desktop%2faudio-output.bin"
xvfb-run -a "$app" --no-media-keys --data-dir "$dir/data" --exit-after 40 --report "$dir/report.json" "$media" >"$dir/app.log" 2>&1 &
run=$!
pids+=("$run")
# The name the system's mixer shows for the app's sound.
mixer_name() { pactl list sink-inputs | sed -n 's/^\s*application\.name = "\(.*\)"$/\1/p' | head -1; }
named() { [[ "$(mixer_name)" == "Rusty Wave" ]]; }
until_true on headset
echo "ok: starts on the chosen device"
echo "    mixer name on the chosen device: $(mixer_name)"
until_true named
pactl unload-module "$headset"
until_true on speakers
echo "ok: unplugged, goes on on the default"
sleep 3
plug headset >/dev/null
until_true on headset
echo "ok: plugged in again, returns to the choice"
pactl list sink-inputs | grep -iE 'application.name|stream-restore|latency|sample spec|client api' | sed 's/^\s*/    /'
wait "$run"
cat "$dir/report.json"; echo

# Starts the app again; the stored choice (or none) is whatever "$dir/data" holds.
start() {
  xvfb-run -a "$app" --no-media-keys --data-dir "$dir/data" --exit-after "$1" "$media" >"$dir/app-again.log" 2>&1 &
  run=$!
  pids+=("$run")
}
index() { pactl list short sink-inputs | awk 'NR==1{print $1}'; }
playing() { [[ -n "$(index)" ]]; }
volume() { pactl list sink-inputs | sed -n 's/^\s*Volume:.*\/ *\([0-9]*\)% *\/.*/\1/p' | head -1; }
quiet() { ! playing; }
# No choice: the system's default output (ALSA, not the server's own interface).
until_true quiet
printf '' >"$dir/data/desktop%2faudio-output.bin"
start 8
until_true playing
sleep 1
# ALSA's sound server plugin names this stream, not the app: shown, not required.
echo "ok: with no choice the mixer says $(mixer_name)"
wait "$run"
# The server keeps a volume by that name: set it, start again, read it.
for choice in 'pulseaudio:headset' ''; do
  until_true quiet
  printf '%s' "$choice" >"$dir/data/desktop%2faudio-output.bin"
  start 8
  until_true playing
  [[ -z "$choice" ]] || until_true named
  pactl set-sink-input-volume "$(index)" 40%
  sleep 2 # the server writes what it remembers after a moment
  wait "$run"
  until_true quiet
  start 6
  until_true playing
  sleep 1
  echo "volume after a restart, choice '${choice:-none}': $(volume)% (set to 40%)"
  pactl set-sink-input-volume "$(index)" 100%
  sleep 2
  wait "$run"
done
