# Changelog

All notable changes to Rusty Wave are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Releases before this file was started are
described by their git tags.

## [Unreleased]

## [1.0.0-rc9.6] - 2026-12-30

The macOS beta is built only when GitHub has a Mac free for it. If this release has no dmg, 1.0.0-rc9.5 stays the newest
one for macOS.

### Added

- On Linux, Settings, "Audio output" chooses the device Rusty Wave plays on, Bluetooth outputs included, apart from the
  system's own choice. If that device is unplugged, the sound goes on on the system default and returns when it is
  plugged in again. The system's volume mixer lists that sound as "Rusty Wave" and remembers its volume.

### Fixed

- H.264 films made with open GOPs could skip a key picture now and then: one picture came out of the decoder after the key picture
  that follows it, and the player then showed it in the key picture's place.
- The packages and the web app no longer contain the paths of the machine they were built on (the home folder's name, the
  cargo and rustup folders, the checkout): release builds name them `/cargo`, `/rustup` and `/rusty-wave`.
- Building from source: `cargo xtask` keeps the compiler flags you pass in `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS` and adds
  its own after them. It used to replace them, so a `--remap-path-prefix` never reached the compiler.

## [1.0.0-rc9.5] - 2026-12-16

The macOS beta is built only when GitHub has a Mac free for it. If this release has no dmg, 1.0.0-rc9.1 stays the newest
one for macOS.

### Added

- On Rusty Bucket, Settings, "Audio output" chooses the device Rusty Wave plays on, apart from the system's own choice.
  If that device is unplugged, the sound goes on on the system default and returns when it is plugged in again.
- A song on the Player screen (in a playlist of songs and videos, for example) shows the visualizer with its title
  and artist instead of a badge on a dark background. Settings, "Now Playing for songs", switches to the album art;
  a song without any keeps the badge. With reduced motion the visualizer stays off until you start it.

### Fixed

- The first scan of a big music folder takes about half as long and no longer freezes the window near the end (10,000
  songs on the desktop: 41 s before, 20 s now; the longest pause went from 0.9 s to 0.05 s).
- The Settings dialog fits a window 600 pixels high on the desktop, with every button it can have.
- Update check: a newer release that has no file for your platform (a release without a macOS dmg, for example) is no
  longer announced, as there would be nothing to download.

## [1.0.0-rc9.4] - 2026-12-16

v1.0.0-rc9.2 and v1.0.0-rc9.3 were tagged but never published (GitHub retired the first one's macOS runner and had
no Mac free for the second). rc9.4 is the same feature set.

**There is no macOS dmg in this release.** The macOS beta stays at 1.0.0-rc9.1. A Mac running rc9.1 may say that a
newer version is available although there is nothing to download: choose "Skip this version".

### Added

- Audio settings: "Crossfade video playlists", under Crossfade. When on, videos in a playlist or the queue
  fade into each other too (the sound blends, the picture changes halfway). Off by default: a video plays to
  its end. The saved audio settings move to format version 2; older ones are taken over as they are.
- "Add to playlist" in the right-click menu of videos, playlists, queue rows and playlist entries too, and for
  the whole queue, with every playlist listed (long menus scroll). Items the library does not know are kept.
- Sort playlists, the list of playlists and the queue by dragging, one row or every picked one, with a line
  where they land. `Alt+Up` and `Alt+Down` move all picked rows as well. What is playing keeps playing.
- Pick several items in every list and grid: `Ctrl+click`, `Shift+click`, `Shift` with the arrows, `Home`,
  `End`, `Page Up` and `Page Down`, `Ctrl+Space`, `Ctrl+A` and `Esc`. `Enter`, `Delete` and `Ctrl+F` act on all
  of them, and the picks stay with their items when the list is sorted or changes.
- "Select all" and "Select none" in the right-click menu of every list with more than one item.
- Echo out on skip: a song skipped in the middle fades away in an echo while the next one comes in (a setting,
  on by default).
- The side menu collapses to icons: the arrow at its top, `Ctrl+B` or its right-click menu.
- The queue and playlists show how many items they hold and how long they play; the tooltips of the next and
  previous buttons name what they will play.

### Changed

- The queue lists what Next will play, in that order, with the current item on top. "Play next" puts items
  behind those added that way before.
- The music button in the player's bar opens the music library.
- The source code moved to <https://github.com/Rusty-Bucket-AI-OS/rusty-wave-media-player>.

### Fixed

- An item reached with Next, Back, or by the queue or a playlist running on now starts from the beginning.
  A saved position is taken up only when the item is played directly (a double-click, Play on that item,
  an opened file) or when the queue is restored at startup.
- Playlists hold videos as well as songs, and "Save queue as playlist" keeps every item of the queue.
- An audio output that is busy or gone is named and retried, and the sound resumes by itself. The note about it
  appears only when the sound really stopped, and can be dismissed.
- The saved library plays right after a start of the desktop app.
- Seeking while paused shows the picture at the place asked for.
- The last entries of a menu taller than the window can be reached.
