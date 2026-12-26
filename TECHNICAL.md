# osu! Map Manager — Technical Details

This document is the deep-dive companion to [README.md](README.md). It covers the
per-page behaviour, safety rules, caches and edge cases in full.

## Basic Workflow

Pages are listed in the left sidebar: `Library` (filter and pick maps),
`Collections` (manage collections and auto-add rules), `Fix & update` (repair,
update and remove other modes), `Shrink files` (compress audio, video and
backgrounds), `Backgrounds` (one background for every map), and `Skins`
(preview, remix and save skins). The bottom of the sidebar holds the global
state every page depends on: the osu! library folder (load, rescan, change
folder, scan options under its `⚙`), the osu! sign-in, and the app version.

1. Open osu! Map Manager.
2. Confirm the auto-detected osu! `Songs` folder in the sidebar (or use `Change folder`).
3. Click `Load my maps` to read your installed beatmaps.
4. On the `Library` page, type in the search box and/or narrow the filter sliders.
5. Review the matching maps; click one to open it in the inspector on the right.
6. Tick the maps you want (`Space` toggles the open map, arrow keys move through the list).
7. Click `Add to collection` and choose a collection, or `New collection…`.
8. `collection.db` is written immediately (a backup is made first).

The app finds your `Songs` folder automatically (the standard install location under
`%LOCALAPPDATA%\osu!`) and derives the osu! install root from it, so it can also read
`osu!.db` and `collection.db` next to `Songs` when they exist.

The app backs up your existing `collection.db` before replacing it, keeping the
last three versions (`collection.db.bak`, `.bak.1`, `.bak.2`).

After a full scan, the app caches the parsed library under `.osu-map-manager`. On the next start it
loads that cache immediately, and the next scan reuses cached maps while parsing newly added `.osu`
files.

## Filtering Maps

Filters are combined together. A map must match every active filter to appear in the result list.

- Search: every word you type must appear somewhere in the artist, title, source, mapper,
  difficulty name or tags. Per-field boxes are under `Search specific fields`.
- Mode: pick one game mode, or `Any`.
- Difficulty and song: drag either end of the Stars, AR, CS, OD, HP, BPM or Length slider
  (hold `Shift` for fine steps) or type exact values in the boxes. A range filter only
  applies once you narrow it; maps with unknown values are hidden only while it is narrowed.

Active filters appear as removable chips above the list. The panel also shows the
equivalent osu! search text, for example `camellia stars>=5.5 mode=osu`.

Some filters shown in the app depend on metadata that may not exist in local `.osu` files. If a
filter such as ranked status or favourite count does not behave as expected, the map data likely
is not available locally yet.

## Writing a Collection

`Add to collection` in the Library adds the selected maps to an existing collection, or
creates a new one (`New collection…` asks for a name and refuses duplicates).

The `Collections` page lists every collection in `collection.db`. For the open collection
you can rename or delete it, add the current selection, replace its contents with the
selection, load it into the selection, remove single maps, and set up auto-add: its own
rule editor (search words, mode, difficulty and song ranges, specific fields — or `Copy from
Library`) decides which newly downloaded maps are added after each scan, and shows how many
maps in your library match the rules today. `Restore backup…`
puts the previous `collection.db` back.

Before writing:

- Close osu! if it is open.
- Make sure the selected maps are the maps you want.
- Keep the backup file until you have confirmed the collection appears correctly in osu!.

After writing, start osu! and check the Collections tab.

## Repairing Maps

The app can detect installed maps that reference missing required files, such as missing audio or
background files.

Open the `Fix & update` page to fix them. Each affected beatmapset lists its missing files
and has its own `Repair` button (or use `Repair all`). Repair redownloads the
beatmapset through the built-in backend and restores only the missing files,
so your local scores and edits are left untouched. The log reports where each download came from
and which files were restored; repaired folders are rescanned automatically afterwards.

If you deleted beatmap backgrounds yourself to save space, turn on `Ignore missing backgrounds`
(on the `Fix & update` page): missing-background findings then
disappear from the issue counts, lists and repair jobs, while missing audio is still reported.
The choice is saved per library.

For downloads via the official osu! API, click `Sign in with osu!`. This opens osu! in your
browser and completes through the backend Worker (which holds the OAuth client secret), then the
app downloads with your user token. Without sign-in, downloads fall back to the mirror.

Your osu! OAuth app must have its callback URL set to exactly
`http://127.0.0.1:3000/callback`, otherwise osu! answers the sign-in page with
401 `invalid_client`.

## Updating Outdated Maps

osu! marks maps with `update to latest version` when the installed `.osu` file no longer matches
the online version. The `Fix & update` page has an `Update outdated maps` card that
does the same comparison in bulk:

1. Click `Check for updates`. The app compares every installed difficulty that has an online
   beatmap id against the current osu!web checksums (the same signal osu! uses). Checking works
   without sign-in, but is paced slower then to respect osu!'s rate limits; signing in spends
   your own quota instead of the shared one and checks faster.
2. Review the outdated sets — each lists which difficulties changed and the online version date.
3. Click `Update all` or update a single set. The app redownloads the beatmapset (official osu!
   API when signed in, mirror otherwise), overwrites it with the latest files, removes
   difficulties deleted upstream, verifies the result against the online checksums, then
   rescans the updated files automatically.

Sets that no longer exist online are reported and skipped. Difficulties without an online
beatmap id cannot be checked.

## Cleaning up Non-Standard Modes

The `Fix & update` page has a `Remove taiko, catch and mania difficulties` card that removes
natively mapped taiko, catch, and mania `.osu` files from your library. Nothing is ticked by
default; tick the modes you want gone, then click `Delete N difficulties…` and confirm.

Converted maps share the original std `.osu` file, so only natively mapped taiko/catch/mania
files can appear here — the original std difficulties are never touched. Deletion is
permanent: the files are removed from disk (not moved to the Recycle Bin), so make sure the
selection matches what you want before confirming.

## Editing Skins

The `Skins` page lists the skins found in your `<osu root>/Skins` folder and previews
each one with a mock gameplay view drawn from the skin's own elements — hit circles with the
`skin.ini` combo colours, approach circles, combo numbers and a moving cursor, honouring the
`skin.ini` switches that visibly change circles and the cursor.

From there you can:

- Replace any element with an asset pooled from every installed skin, and import your own
  image files straight into the matching element slots.
- Scale the cursor with a single `Cursor size` control that keeps each file's exact pixel
  canvas.
- Save the result as a complete copy of the base skin named `<skin name> v1` (then `v2`, and
  so on, skipping versions that already exist). The base skin is never modified.

## Shrinking Beatmap Assets

The `Shrink files` page compresses song audio, background video/images and skins to save disk:

1. Scan your library, then open `Shrink` and click `Analyze library` (and optionally
   `Analyze skins` for `<osu root>/Skins`).
2. Review the totals; checking and shrinking can be stopped or paused at any time.
3. Click `Shrink N set(s)` to process everything analyzed.

Rules that keep the library safe:

- Only file *contents* ever change: filenames and `.osu`/`.osb` files are never
  touched, so maps keep submitting scores. Close osu! first.
- Song audio goes to 192k MP3 / OGG q6, video to H.264 ≤720p without audio,
  images are downscaled past 1920px with a quality pass. Files that would grow
  are kept untouched instead of failing.
- Storyboard `Sample` sounds count as protected references (never orphans).
- Already-shrunk files are remembered in `.osu-map-manager/shrink_cache.json`
  and skipped on later runs — no wasted re-encodes, no stacked JPEG generations.
  Changing quality settings re-plans affected files; `Clear shrink cache` forgets all.
- `.wav` hitsounds, `.osu`/`.osb`/`skin.ini` and animated `.gif` are never touched.
- Anything convertible only via a rename (`.flv` video, `.wav` song audio) is
  skipped outright rather than risking checksum changes.
- Each folder is zipped under `.osu-map-manager/shrink-backups` first; restore any
  backup from the page if something looks wrong in-game.
- Optional extras, both default off: delete media nothing references, and remove
  background videos entirely (the game shows the background image instead).
- Skins get a pixels-exact pass only (same names, same dimensions, tighter encodes);
  `skin.ini` and skin sounds are left alone.

## Backgrounds: One Background for Every Beatmap

The `Backgrounds` page applies one change across the whole scanned library. Its first tool
replaces the background of every beatmap with a single image — **without ever altering
`.osu` or `.osb` files**:

1. Scan your library, then open `Backgrounds` and click `Choose image…` (jpg, png, webp or bmp).
2. Check the preview, then click `Set background on N set(s)`. A confirmation dialog
   states the scope before anything is written. Close osu! first.
3. For every background file the scanned charts reference, the image content is
   overwritten with the imported image — re-encoded to match each file's extension
   (`.jpg` targets get JPEG, `.png` targets get PNG, past 1920px wide it is
   downscaled like `Shrink files`), so every difficulty shows the same background.

Because chart files are only ever *read*, map checksums do not change: local scores
keep matching, osu! keeps submitting scores, and collections stay valid. Sprite and
video lines are ignored — storyboard art is never touched. Charts without a
background line keep their look (adding one would require editing the chart). The
app rescans the library automatically when the job finishes, and the page shows
per-folder progress, an activity log, and per-folder failures if a set folder went
missing since the scan.

### Caching

Files already containing the imported image are remembered in
`.osu-map-manager/extras_cache.json`, so running the apply again with the same image
is fast: cached files are skipped entirely (no rewrite, no new backup) and the log
reports them as "already up to date". Applying a *different* image ignores the cache
and rewrites everything. Entries are conservative — if a file's size or modification
time changed since the job wrote it (an outside edit, or a rollback restoring the
original), the entry no longer counts and the file is replaced again.

### Rolling back

Every apply writes a rollback manifest (plus backup copies of each replaced image)
under `.osu-map-manager/extras-backups/`. The `Undo` card shows the newest apply
and can undo it:

1. Click `↩ Undo background change`. Close osu! first.
2. Every replaced background file gets its original content back, byte-identical.
   Backgrounds the job *created* (a chart referenced a file that was missing) are
   removed again.

When a rollback completes cleanly its manifest and backup files are deleted; rolling
back an older apply is then possible if several applies were made in a row. Folders
that fail (for example because the set was deleted since the scan) keep their rollback
data so the attempt can be repeated.

## Exporting a Map List

Use `Export list (TSV)…` in the selection bar's `☰` menu when you want a plain-text (TSV) list of the selected maps before saving a collection.

## Updating the App

`Check for updates` at the bottom of the sidebar (next to the version number) checks
GitHub Releases for a newer version; when one is known it turns into `Update to vX.Y.Z`. If one is available, `Download & restart` fetches it, replaces the app
executable, and restarts the app automatically. Checking is manual; nothing happens in the
background. The setup exe attached to each release handles fresh installs and
manual upgrades; the updater always swaps the executable from the release zip.

## Notes and Limitations

- The app scans local files; it does not automatically know everything shown on osu!web.
- Some osu!web-only fields need API-backed metadata before they can be matched reliably.
- Close osu! before replacing `collection.db`.
- Keep backups until you confirm the result in osu!.

## References

- [osu! beatmap search wiki](https://osu.ppy.sh/wiki/en/Beatmap_search)
