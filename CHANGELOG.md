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
- "Add to playlist" in the right-click menu of videos, playlists, queue rows and playlist entries too, and for
  the whole queue, with every playlist listed (long menus scroll). Items the library does not know are kept.
- Sort playlists, the list of playlists and the queue by dragging, one row or every picked one, with a line
  where they land. `Alt+Up` and `Alt+Down` move all picked rows as well. What is playing keeps playing.
- Pick several items in every list and grid: `Ctrl+click`, `Shift+click`, `Shift` with the arrows, `Home`,
  `End`, `Page Up` and `Page Down`, `Ctrl+Space`, `Ctrl+A` and `Esc`. `Enter`, `Delete` and `Ctrl+F` act on all
  of them, and the picks stay with their items when the list is sorted or changes.
- "Select all" and "Select none" in the right-click menu of every list with more than one item.

### Fixed

- An item reached with Next, Back, or by the queue or a playlist running on now starts from the beginning.
  A saved position is taken up only when the item is played directly (a double-click, Play on that item,
  an opened file) or when the queue is restored at startup.
