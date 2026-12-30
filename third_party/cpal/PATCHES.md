# Patches to cpal 0.18.2

Upstream: https://github.com/RustAudio/cpal (Apache-2.0, see `LICENSE`). Vendored because the PulseAudio host hard-codes its client name,
`cpal-pulseaudio-<pid>`: volume mixers showed that instead of the app, and the server, which remembers a volume by that name, forgot it at
every start.

1. `src/host/pulseaudio/mod.rs`: new `Host::with_client_name(name)`; `Host::new()` calls it with the old name, so nothing else changes.
2. `src/platform/mod.rs`: `PulseAudioHost` is exported like `PipeWireHost`, so an app can call the constructor.
3. `Cargo.toml`: the dev-dependencies and the examples were dropped. Everything else is unchanged (the examples, CI and contributor
   files of the upstream repository are not copied).

Upstream pull request RustAudio/cpal#1409 (open when this was written) names the application and its streams for PulseAudio and PipeWire.
Once a release has that, drop this copy and use it.
