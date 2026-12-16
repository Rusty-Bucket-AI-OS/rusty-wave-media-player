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
until_true on headset
echo "ok: starts on the chosen device"
pactl unload-module "$headset"
until_true on speakers
echo "ok: unplugged, goes on on the default"
sleep 3
plug headset >/dev/null
until_true on headset
echo "ok: plugged in again, returns to the choice"
pactl list sink-inputs | grep -iE 'application.name|latency|sample spec|client api' | sed 's/^\s*/    /'
wait "$run"
cat "$dir/report.json"; echo
