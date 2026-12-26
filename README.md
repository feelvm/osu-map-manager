# osu! Map Manager

A desktop tool for creating and maintaining osu! collections from the beatmaps
already installed on your Windows PC. Scan your `Songs` folder, filter maps by
artist, title, mapper, star rating, length, mode and more, then write the
results into osu!'s `collection.db`.

> Looking for per-page details, safety rules, caches and edge cases? See
> [TECHNICAL.md](TECHNICAL.md).

## Screenshots

| | |
| :---: | :---: |
| **Library**<br>Search, filter and preview your local maps. | **Collections**<br>Review, edit and auto-add to collections. |
| ![Library page](docs/screenshots/library.png) | ![Collections page](docs/screenshots/collections.png) |
| **Fix & update**<br>Repair missing files, update outdated maps, remove extra modes. | **Shrink files**<br>See how much disk space compression saves. |
| ![Fix & update page](docs/screenshots/fix-update.png) | ![Shrink files page](docs/screenshots/shrink-files.png) |
| **Backgrounds**<br>Apply one image as every map's background. | **Skins**<br>Preview installed skins and remix their elements. |
| ![Backgrounds page](docs/screenshots/backgrounds.png) | ![Skins page](docs/screenshots/skins.png) |

## Features

- Find maps in your local library with osu!-style filters, and preview map backgrounds and audio (via FFmpeg).
- Build, inspect and edit collections, and save them to `collection.db` (with automatic backups).
- Export a TSV list of selected maps.
- Detect maps with missing audio or backgrounds and repair the affected beatmapsets — presets you deleted on purpose can be ignored.
- Update outdated maps from the online versions, and delete natively mapped taiko/catch/mania `.osu` files you don't want.
- Shrink files: compress audio, videos, images and skins to save disk, with backups and undo.
- Skins: preview installed skins and remix their elements.
- Backgrounds: set one image as the background of every beatmap without touching `.osu`/`.osb` files (undo included).
- Update the app itself from GitHub Releases.

## Requirements

- [osu!](https://osu.ppy.sh/home/download) with a local `Songs` folder
- [FFmpeg](https://ffmpeg.org/download.html) on `PATH`, in `FFMPEG_PATH`, or beside the app executable

## Install

**Installer:** grab `osu-map-manager-windows-x86_64-setup.exe` from
[Releases](https://github.com/feelvm/osu-map-manager/releases) and run it. It
installs for the current user without an administrator prompt; the setup dialog
also offers an all-users install (which asks for administrator approval). Both
create Start Menu shortcuts, an optional desktop shortcut and an uninstaller.
For an unattended per-user install, run
`osu-map-manager-windows-x86_64-setup.exe /S`.

**Portable:** grab `osu-map-manager-windows-x86_64.zip` instead, unzip, and run
`osu-map-manager.exe` from anywhere.

Every release also publishes `checksums.txt` with the SHA-256 of both files.

**Build from source:** requires
[Rustup](https://doc.rust-lang.org/cargo/getting-started/installation.html):

```powershell
cargo run --release
```

**Build the installer:** after `cargo build --release`, the setup exe embeds the
built app, so build the uninstaller first and then the setup:

```powershell
cargo build --release --locked --manifest-path installers/windows/Cargo.toml -p osu-map-manager-uninstaller
cargo build --release --locked --manifest-path installers/windows/Cargo.toml -p osu-map-manager-setup
```

The result is `installers/windows/target/release/osu-map-manager-setup.exe`.

## Usage

Pages are listed in the left sidebar: `Library`, `Collections`, `Fix & update`,
`Shrink files`, `Backgrounds`, and `Skins`. The bottom of the sidebar always shows
your osu! library folder, your osu! sign-in and the app version.

1. Click `Load my maps` in the sidebar to read your installed beatmaps.
2. On the `Library` page, type in the search box or drag the filter sliders.
3. Tick the maps you want (or `Select all`).
4. Click `Add to collection` and pick an existing collection or `New collection…`.

## License

Copyright (C) 2026 Stanislav

This program is free software: you can redistribute it and/or modify it under
the terms of the GNU General Public License as published by the Free Software
Foundation, version 3. The full text is in [LICENSE](LICENSE); the source is
provided without warranty — see the license for details.
