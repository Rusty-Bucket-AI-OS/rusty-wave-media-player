# Changelog

All notable changes to Rusty Wave are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Releases before this file was started are
described by their git tags.

## [Unreleased]

### Added

- Audio settings: "Crossfade video playlists", under Crossfade. When on, videos in a playlist or the queue
  fade into each other too (the sound blends, the picture changes halfway). Off by default: a video plays to
  its end. The saved audio settings move to format version 2; older ones are taken over as they are.

### Fixed

- An item reached with Next, Back, or by the queue or a playlist running on now starts from the beginning.
  A saved position is taken up only when the item is played directly (a double-click, Play on that item,
  an opened file) or when the queue is restored at startup.
