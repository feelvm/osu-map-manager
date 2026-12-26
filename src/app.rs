use crate::{
    app_icon,
    app_update::{self, AppRelease},
    collection,
    extras::{self, ExtrasEvent, ExtrasManifest, RollbackEvent},
    local::{self, LibraryScan, LocalBeatmap, LocalBeatmapSet, RepairSeverity, ScanEvent},
    osu_db,
    osu_oauth::{self, OauthSession},
    query::{
        AR_RANGE, BPM_RANGE, BeatmapFilters, CS_RANGE, HP_RANGE, ModeFilter, OD_RANGE, RangeFilter,
        STARS_RANGE,
    },
    shrink::{self, SetShrinkReport, ShrinkEvent, ShrinkJob},
    skin_editor::SkinEditorState,
    ui,
    updates::{self, OutdatedSet},
};
use anyhow::{Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

// The UI layer, one module per area. They are children of `app`, so they
// share the private state and helpers below.
mod collections_page;
mod library;
mod maintenance;
mod shell;
mod tools;

const BEATMAPSET_DOWNLOAD_DELAY: Duration = Duration::from_secs(2);
const SCAN_CACHE_VERSION: u32 = 5;
/// Minimum interval between repair-job rebuilds while a scan is streaming.
/// When many maps have missing files, `problems.len()` (part of the rebuild
/// key) grows on every streamed map event, so without this the whole-library
/// rebuild runs nearly every frame for the entire scan.
const REPAIR_JOBS_REBUILD_INTERVAL: Duration = Duration::from_secs(1);
/// Job cards rendered on the Maintenance tab before the list is cut off. When
/// every map is flagged (e.g. deleted backgrounds) there can be thousands of
/// cards and egui lays all of them out on every frame the tab is open; the
/// totals above the list and `Repair all` still cover the full set.
const MAX_RENDERED_REPAIR_JOBS: usize = 200;
/// Raw issue rows rendered before the list is cut off (same rationale).
/// Most recent repair-log entries rendered; older ones stay hidden while the
/// totals and progress bar above cover the whole batch.
const MAX_RENDERED_REPAIR_LOG: usize = 50;
const BACKGROUND_CACHE_LIMIT: usize = 24;
const BACKGROUND_PREVIEW_WIDTH: u16 = 1200;
const BACKGROUND_PREVIEW_HEIGHT: u16 = 675;
/// Fixed on-screen height of the inspector background box. Every background
/// (and the missing-background banner) renders at exactly this size.
const MAP_PREVIEW_HEIGHT: f32 = 270.0;
/// Fixed on-screen height of the Extras tab's imported-image preview box.
const EXTRAS_PREVIEW_HEIGHT: f32 = 320.0;
/// How many neighbors on each side of the selected map get decoded ahead of
/// time so stepping through the list usually hits the cache.
const BACKGROUND_PREFETCH_RADIUS: usize = 3;
/// Upper bound on concurrent background decodes so fast scrolling cannot pile
/// up threads and starve the currently visible preview.
const BACKGROUND_MAX_IN_FLIGHT: usize = 4;
/// Delay between update-check metadata requests so a big library does not
/// hammer the osu! API through the Worker.
const UPDATE_CHECK_DELAY: Duration = Duration::from_millis(300);
/// Slower pacing for unsigned checks: those spend the Worker's shared app
/// quota, which osu! asks clients to keep under 60 req/min (~1 req/s).
/// Signed-in checks spend the user's own quota instead.
const UPDATE_CHECK_DELAY_ANONYMOUS: Duration = Duration::from_millis(1100);

pub struct MapManagerApp {
    /// App icon decoded from `app.ico`, drawn beside the top-bar title.
    app_logo: Option<egui::TextureHandle>,
    active_tab: AppTab,
    filters: BeatmapFilters,
    /// Transient action results shown bottom-right on every page.
    toasts: Vec<ui::Toast>,
    /// Open "name a collection" dialog (new or rename), if any.
    name_dialog: Option<NameDialog>,
    /// Auto-add rules edited but not yet written (saved once the pointer
    /// is released, not on every slider frame).
    auto_rules_dirty: bool,
    /// Set by keyboard navigation so the map list scrolls the inspected row
    /// into view on the next frame.
    scroll_to_inspected: bool,
    songs_dir: String,
    /// Whether the raw Songs-folder path field is shown. Hidden behind a
    /// "Change…" button once a folder is detected so the first screen is a
    /// status, not a filesystem path.
    songs_dir_editing: bool,
    /// osu! root derived from `songs_dir` (its parent when pointing at a
    /// `Songs` folder). Tracks which install the per-library state belongs to.
    loaded_root: String,
    collection_name: String,
    collections: Vec<collection::CollectionEntry>,
    selected_collection_index: Option<usize>,
    collection_missing_hashes: Vec<String>,
    collection_notice: Option<CollectionNotice>,
    oauth_session: Option<OauthSession>,
    oauth_status: String,
    oauth_pending_url: Option<String>,
    is_signing_in: bool,
    selected_maps: Vec<LocalBeatmap>,
    selected_md5s: BTreeSet<String>,
    filtered_map_indexes: Vec<usize>,
    filtered_cache_key: FilteredCacheKey,
    /// md5 → position inside `filtered_map_indexes`, rebuilt together with
    /// the filtered list so inspector/prefetch lookups stay O(1) instead of
    /// scanning the list every frame.
    filtered_pos_by_map_index: HashMap<usize, usize>,
    /// md5 → position inside the scan's map list. Rebuilds when the scan
    /// generation changes and extends incrementally while a scan streams
    /// new maps in, so lookups stay O(1) even mid-scan.
    md5_to_map_index: HashMap<String, usize>,
    /// Scan generation the md5 index was built for (`u64::MAX` = never).
    md5_index_generation: u64,
    /// How many `scan.maps` entries the md5 index already covers.
    md5_index_built_len: usize,
    /// Cached `collection_backup_info` result: re-parsing `collection.db`
    /// every frame (sidebar + center + dialogs all ask for it) means disk
    /// I/O plus a full parse at 60 fps. The key is the db path plus the
    /// backup file's size/mtime, so saves and restores invalidate it.
    backup_info_cache_path: Option<PathBuf>,
    backup_info_cache_file: Option<(u64, u64, u32)>,
    backup_info_cached: Option<BackupInfo>,
    /// Cached md5 → map lookup for the selected collection's contents.
    /// Rebuilding it from the whole scan every frame is O(library) per
    /// frame; the key is (selected collection, scan generation).
    collection_contents_key: (Option<usize>, u64),
    collection_contents_cache: BTreeMap<String, LocalBeatmap>,
    /// Per-collection auto-add settings, persisted in a sidecar JSON next to
    /// the scan cache (`collection.db` is osu!'s format and cannot carry
    /// map-manager-specific fields).
    auto_collections: collection::AutoCollectionStore,
    /// md5s seen in the last completed scan — the baseline deciding which
    /// freshly scanned maps count as "newly downloaded" for auto-add.
    /// Deliberately not trimmed by folder pruning, so repair/update rescans
    /// diff against the full previous library.
    last_scan_md5s: HashSet<String>,
    /// Cached "N library maps match" count for the auto-add editor, keyed by
    /// the collection's filters + scan generation (same idea as
    /// `filtered_cache_key`).
    auto_match_cache_key: (BeatmapFilters, u64),
    auto_match_cache_count: Option<usize>,
    /// Bumped on every scan mutation (finish, stop, prune, delete) so the
    /// filtered-list and repair-job caches cannot go stale when the map count
    /// alone does not change.
    scan_generation: u64,
    repair_jobs_cache: Vec<RepairJob>,
    repair_jobs_cache_key: String,
    /// Last time the repair-jobs cache was rebuilt, used to rate-limit
    /// rebuilds while a scan is streaming (see `refresh_repair_jobs`).
    repair_jobs_last_rebuild: Instant,
    scan: Option<Arc<LibraryScan>>,
    /// Failure messages from the off-thread scan-cache writer.
    cache_save_rx: Option<mpsc::Receiver<String>>,
    /// Startup library load running on a worker thread: `(osu root, scan)`.
    /// Discarded when the root changed before it lands.
    scan_cache_rx: Option<mpsc::Receiver<(String, Option<Arc<LibraryScan>>)>>,
    is_scanning: bool,
    is_repairing: bool,
    skip_parse_timeouts: bool,
    skip_parse_errors: bool,
    delete_taiko: bool,
    delete_catch: bool,
    delete_mania: bool,
    scanned_maps: usize,
    scan_total: usize,
    matched_maps: usize,
    star_parse_error: Option<String>,
    repair_progress: String,
    repair_total: usize,
    repair_done: usize,
    repair_successes: usize,
    repair_failures: usize,
    repair_log: Vec<RepairLogEntry>,
    repair_touched_folders: BTreeSet<PathBuf>,
    repair_ignores: RepairIgnoreStore,
    outdated_sets: Vec<OutdatedSet>,
    is_checking_updates: bool,
    update_check_pause: Option<Arc<AtomicBool>>,
    update_check_cancel: Option<Arc<AtomicBool>>,
    update_check_done: usize,
    update_check_total: usize,
    update_check_uncheckable: usize,
    update_unavailable: usize,
    update_skipped: usize,
    /// osu!.db pre-filter context for the latest/current check: why the
    /// filter is unavailable or how many sets it removed. Rendered as its
    /// own persistent label so progress messages cannot flash it away.
    update_check_db_note: Option<String>,
    update_check_status: String,
    is_updating: bool,
    update_pause: Option<Arc<AtomicBool>>,
    update_cancel: Option<Arc<AtomicBool>>,
    update_progress: String,
    update_total: usize,
    update_done: usize,
    update_successes: usize,
    update_failures: usize,
    update_log: Vec<RepairLogEntry>,
    update_touched_folders: BTreeSet<PathBuf>,
    // ── App self-update (passive startup highlight + manual button) ──
    app_update_rx: Option<Receiver<AppUpdateEvent>>,
    app_update_window_open: bool,
    app_update_checking: bool,
    /// `true` while the one-shot startup check runs; its result never
    /// touches the status bar, it only drives the button highlight.
    app_update_background_check: bool,
    app_update_status: String,
    app_update_release: Option<AppRelease>,
    app_update_up_to_date: bool,
    app_update_downloading: bool,
    app_update_downloaded: u64,
    app_update_total: Option<u64>,
    app_update_installing: bool,
    app_update_error: Option<String>,
    expanded_map_md5: Option<String>,
    delete_confirmation: Option<DeleteIntent>,
    background_preview_path: Option<PathBuf>,
    background_preview: Option<egui::TextureHandle>,
    background_preview_error: Option<String>,
    background_load_tx: mpsc::Sender<(PathBuf, Result<egui::ColorImage>)>,
    background_load_rx: mpsc::Receiver<(PathBuf, Result<egui::ColorImage>)>,
    background_in_flight: HashSet<PathBuf>,
    background_cache: HashMap<PathBuf, egui::TextureHandle>,
    background_cache_order: Vec<PathBuf>,
    audio_backend: Option<AudioBackend>,
    audio_player: Option<AudioPlayer>,
    audio_volume: f32,
    status: String,
    scan_rx: Option<Receiver<ScanEvent>>,
    scan_cancel: Option<Arc<AtomicBool>>,
    repair_rx: Option<Receiver<RepairEvent>>,
    oauth_rx: Option<Receiver<Result<OauthSession>>>,
    update_check_rx: Option<Receiver<UpdateCheckEvent>>,
    update_rx: Option<Receiver<UpdateEvent>>,
    // ── Shrink tab ──
    shrink_reports: Vec<SetShrinkReport>,
    shrink_options: shrink::ShrinkOptions,
    /// ffprobe results reused across analyses (path + size + mtime key).
    shrink_probe_cache: shrink::ProbeCache,
    is_analyzing: bool,
    analysis_done: usize,
    analysis_total: usize,
    analysis_rx: Option<Receiver<ShrinkAnalysisEvent>>,
    analysis_cancel: Option<Arc<AtomicBool>>,
    analysis_pause: Option<Arc<AtomicBool>>,
    is_shrinking: bool,
    shrink_progress: String,
    shrink_total_assets: usize,
    shrink_done_assets: usize,
    shrink_saved_bytes: u64,
    shrink_successes: usize,
    shrink_failures: usize,
    shrink_log: Vec<JobLogEntry>,
    shrink_rx: Option<Receiver<ShrinkEvent>>,
    shrink_cancel: Option<Arc<AtomicBool>>,
    shrink_pause: Option<Arc<AtomicBool>>,
    shrink_touched_folders: BTreeSet<PathBuf>,
    shrink_backups: Vec<ShrinkBackupRecord>,
    // ── Extras tab ──
    /// Imported image ready to apply: validated, decoded for the preview and
    /// kept as raw bytes so every folder gets a byte-identical copy.
    extras_image_bytes: Option<Arc<Vec<u8>>>,
    /// Lowercase content format of the imported image (jpg/png/webp/bmp).
    extras_image_ext: Option<String>,
    extras_image_name: Option<String>,
    extras_image_texture: Option<egui::TextureHandle>,
    extras_image_size: Option<(u32, u32)>,
    extras_image_rx: Option<Receiver<Result<ExtrasImage>>>,
    extras_running: bool,
    extras_progress: String,
    extras_folders_done: usize,
    extras_folders_total: usize,
    extras_files_replaced: usize,
    extras_files_cached: usize,
    extras_files_skipped: usize,
    extras_successes: usize,
    extras_failures: usize,
    extras_log: Vec<JobLogEntry>,
    extras_rx: Option<Receiver<ExtrasEvent>>,
    extras_cancel: Option<Arc<AtomicBool>>,
    extras_touched_folders: BTreeSet<PathBuf>,
    // ── Extras rollback ──
    /// Summary of the newest apply job's manifest on disk; the rollback
    /// card offers to undo exactly this job.
    extras_last_job: Option<LastExtrasJob>,
    extras_last_job_loaded: bool,
    extras_rolling_back: bool,
    rollback_progress: String,
    rollback_folders_done: usize,
    rollback_folders_total: usize,
    rollback_restored: usize,
    rollback_successes: usize,
    rollback_failures: usize,
    rollback_rx: Option<Receiver<RollbackEvent>>,
    rollback_cancel: Option<Arc<AtomicBool>>,
    rollback_touched_folders: BTreeSet<PathBuf>,
    skin_editor: SkinEditorState,
}

#[derive(Debug, Clone)]
enum DeleteIntent {
    Collection(String),
    NonStdModes(usize),
    RestoreBackup,
    SaveCollection {
        name: String,
        maps: usize,
        hashes: usize,
        exists: bool,
    },
    /// Bulk background replacement asks for explicit confirmation because it
    /// overwrites the background image files across the whole library.
    SetBackground {
        sets: usize,
    },
    /// Shrink overwrites the audio/video/image contents of every analyzed
    /// set, so it confirms just like the other whole-library writes.
    ShrinkRun {
        sets: usize,
    },
    RestoringShrinkBackup {
        index: usize,
        folder: String,
    },
    ExtrasRollback {
        folders: usize,
        image_name: String,
    },
    /// Replacing a non-empty selection with a collection's maps discards
    /// the current picks, so it confirms first.
    LoadCollection {
        name: String,
        replaces: usize,
    },
}

/// What the shared name dialog is naming.
#[derive(Debug, Clone)]
enum NameDialogKind {
    NewCollection,
    RenameCollection { old: String },
}

#[derive(Debug, Clone)]
struct NameDialog {
    kind: NameDialogKind,
    name: String,
    /// New collections only: write the current selection into it.
    include_selection: bool,
    error: Option<String>,
}

/// Inline result of the last collection action, shown on the Collections
/// page itself instead of only in the bottom status bar.
#[derive(Clone)]
struct CollectionNotice {
    ok: bool,
    message: String,
}

/// What the automatic backup holds: when it was written and how many
/// collections/maps it contains. Shown next to the undo button and inside
/// its confirmation so the restore point is obvious.
#[derive(Clone)]
struct BackupInfo {
    when: String,
    collections: usize,
    maps: usize,
}

fn collection_backup_info(db_path: Option<PathBuf>) -> Option<BackupInfo> {
    let backup = db_path?.with_extension("db.bak");
    let modified = fs::metadata(&backup).ok()?.modified().ok()?;
    let when = chrono::DateTime::<chrono::Local>::from(modified)
        .format("%Y-%m-%d %H:%M")
        .to_string();
    let (collections, maps) = collection::load_collection_db(&backup)
        .map(|db| {
            (
                db.collections.len(),
                db.collections.iter().map(|c| c.hashes.len()).sum(),
            )
        })
        .unwrap_or((0, 0));
    Some(BackupInfo {
        when,
        collections,
        maps,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppTab {
    Library,
    Collections,
    Maintenance,
    Shrink,
    SkinEditor,
    Extras,
}

impl AppTab {
    fn label(self) -> &'static str {
        match self {
            Self::Library => "Library",
            Self::Collections => "Collections",
            Self::Maintenance => "Fix & update",
            Self::Shrink => "Shrink files",
            Self::SkinEditor => "Skins",
            Self::Extras => "Backgrounds",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Library => "Find maps and pick the ones you want in a collection.",
            Self::Collections => {
                "Organize maps into osu! collections. Close osu! before making changes."
            }
            Self::Maintenance => {
                "Repair missing files, update outdated maps and remove unwanted modes."
            }
            Self::Shrink => {
                "Compress audio, video and images to free disk space. Scores keep working."
            }
            Self::SkinEditor => "Preview installed skins and remix them into a new copy.",
            Self::Extras => "Use one image as the background of every map. Fully undoable.",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Library => ui::icon::LIBRARY,
            Self::Collections => ui::icon::COLLECTIONS,
            Self::Maintenance => ui::icon::FIX,
            Self::Shrink => ui::icon::SHRINK,
            Self::SkinEditor => ui::icon::SKINS,
            Self::Extras => ui::icon::BACKGROUNDS,
        }
    }
}

/// Long-lived audio output device, opened once and shared by every preview.
/// Reopening the default device per track is slow and can fail on devices
/// that allow only one open handle.
struct AudioBackend {
    _stream: rodio::OutputStream,
    handle: rodio::OutputStreamHandle,
}

struct AudioPlayer {
    sink: rodio::Sink,
    path: PathBuf,
}

struct FfmpegPcmSource {
    child: std::process::Child,
    stdout: io::BufReader<std::process::ChildStdout>,
}

impl AudioPlayer {
    fn start(stream_handle: &rodio::OutputStreamHandle, path: &Path, volume: f32) -> Result<Self> {
        let sink = rodio::Sink::try_new(stream_handle).context("creating the audio player")?;
        let source = FfmpegPcmSource::spawn(path)?;
        sink.set_volume(volume);
        sink.append(source);
        sink.play();
        Ok(Self {
            sink,
            path: path.to_owned(),
        })
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.sink.stop();
    }
}

impl FfmpegPcmSource {
    const CHANNELS: u16 = 2;
    const SAMPLE_RATE: u32 = 44_100;

    fn spawn(path: &Path) -> Result<Self> {
        let mut command = std::process::Command::new(ffmpeg_executable());
        command
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(path)
            .args([
                "-vn",
                "-f",
                "s16le",
                "-acodec",
                "pcm_s16le",
                "-ac",
                "2",
                "-ar",
                "44100",
                "pipe:1",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }

        let mut child = command.spawn().with_context(
            || "starting FFmpeg; install FFmpeg or place ffmpeg.exe beside the app",
        )?;
        let stdout = child
            .stdout
            .take()
            .context("capturing decoded audio from FFmpeg")?;
        Ok(Self {
            child,
            stdout: io::BufReader::new(stdout),
        })
    }
}

impl Iterator for FfmpegPcmSource {
    type Item = i16;

    fn next(&mut self) -> Option<Self::Item> {
        let mut bytes = [0_u8; 2];
        std::io::Read::read_exact(&mut self.stdout, &mut bytes)
            .ok()
            .map(|()| i16::from_le_bytes(bytes))
    }
}

impl rodio::Source for FfmpegPcmSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        Self::CHANNELS
    }

    fn sample_rate(&self) -> u32 {
        Self::SAMPLE_RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

impl Drop for FfmpegPcmSource {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug)]
enum AppUpdateEvent {
    CheckResult(Result<Option<AppRelease>, String>),
    DownloadProgress { done: u64, total: Option<u64> },
    DownloadFinished,
    Failed { message: String },
}

/// Shared by the startup highlight check and the manual "Check now" button.
fn spawn_app_update_check_worker(tx: mpsc::Sender<AppUpdateEvent>) {
    std::thread::spawn(move || {
        let current = app_update::current_version_text();
        let result = match app_update::fetch_latest_release() {
            Ok(None) => Ok(None),
            Ok(Some(release)) if !app_update::is_newer_version(&release.tag, &current) => Ok(None),
            Ok(Some(release)) => Ok(Some(release)),
            Err(err) => Err(format!("{err:#}")),
        };
        let _ = tx.send(AppUpdateEvent::CheckResult(result));
    });
}

#[derive(Debug)]
enum RepairEvent {
    Started {
        total: usize,
    },
    Opening {
        beatmapset_id: i64,
        index: usize,
        total: usize,
    },
    Repaired {
        beatmapset_id: i64,
        folders: Vec<PathBuf>,
        restored_files: Vec<String>,
        download_source: String,
        ignored_after_success: Vec<IgnoredRepairIssue>,
    },
    Failed {
        beatmapset_id: i64,
        message: String,
    },
    Finished,
}

#[derive(Debug)]
enum UpdateCheckEvent {
    Started {
        total: usize,
        uncheckable: usize,
        /// Sets removed by the osu!.db pre-filter before any network
        /// request; counted once instead of logged per set.
        db_skipped: usize,
        /// Context about the osu!.db pre-filter: either why it is
        /// unavailable (every set will be checked online) or how many sets
        /// it removed.
        db_note: Option<String>,
    },
    Checked {
        done: usize,
        total: usize,
    },
    Found(OutdatedSet),
    Skipped {
        beatmapset_id: i64,
        reason: String,
    },
    Unavailable {
        beatmapset_id: Option<i64>,
        reason: String,
    },
    Finished,
}

#[derive(Debug)]
enum UpdateEvent {
    Started {
        total: usize,
    },
    Opening {
        beatmapset_id: i64,
        index: usize,
        total: usize,
    },
    Updated {
        beatmapset_id: i64,
        folders: Vec<PathBuf>,
        written: usize,
        removed: usize,
        download_source: String,
        checksum_note: Option<String>,
    },
    Failed {
        beatmapset_id: i64,
        message: String,
    },
    Finished,
}

#[derive(Debug, Clone)]
struct RepairLogEntry {
    beatmapset_id: i64,
    status: RepairLogStatus,
    message: String,
}

#[derive(Debug)]
enum ShrinkAnalysisEvent {
    Started { sets: usize },
    Report { report: SetShrinkReport },
    Finished { cache: shrink::ProbeCache },
}

#[derive(Debug, Clone)]
/// One row in a batch job's activity log. Shared by the Shrink and Extras
/// tabs, whose logs carry the same label/status/message shape.
struct JobLogEntry {
    label: String,
    status: RepairLogStatus,
    message: String,
}

/// An image picked for the Extras background job: decoded once on a worker
/// thread (which also validates that osu! can load it), then kept as raw
/// bytes for the per-folder copies plus a downscaled preview for the UI.
struct ExtrasImage {
    bytes: Arc<Vec<u8>>,
    ext: String,
    preview: egui::ColorImage,
    size: (u32, u32),
}

/// What the newest rollback manifest on disk says, enough for the Extras
/// rollback card. The full manifest is read by the rollback worker only.
#[derive(Debug, Clone)]
struct LastExtrasJob {
    manifest_path: PathBuf,
    when: String,
    image_name: String,
    folders: usize,
}

/// One session backup: the zip plus the set folder it restores.
#[derive(Debug, Clone)]
struct ShrinkBackupRecord {
    zip: PathBuf,
    folder: PathBuf,
}

#[derive(Debug, Clone, Copy)]
enum RepairLogStatus {
    InProgress,
    Success,
    Failed,
    /// Nothing was wrong — the item did not need the action (e.g. ranked,
    /// qualified or loved beatmapsets, which the update check skips).
    Skipped,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RepairIgnoreStore {
    entries: Vec<IgnoredRepairIssue>,
    /// When set, missing-background issues are hidden from counts, lists and
    /// repair jobs entirely — for libraries whose backgrounds were deleted
    /// deliberately to save space. Persisted so the choice survives restarts.
    #[serde(default)]
    ignore_missing_backgrounds: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScanCacheFile {
    version: u32,
    scan: LibraryScan,
}

/// Serialize-only twin of [`ScanCacheFile`]: borrows the scan so saving a
/// 100k-map library never deep-copies it on the UI thread.
#[derive(Serialize)]
struct ScanCacheRef<'a> {
    version: u32,
    scan: &'a LibraryScan,
}

/// What the filtered map list depends on. Compared structurally per frame —
/// serializing the filters to JSON every frame used to cost more than the
/// comparison it replaced.
#[derive(Debug, Clone, PartialEq)]
struct FilteredCacheKey {
    filters: BeatmapFilters,
    generation: u64,
    map_count: usize,
}

/// While a scan streams, the filtered list rebuilds at most once per this
/// many newly discovered maps (the next generation change rebuilds all).
const FILTER_REBUILD_BATCH: usize = 512;

/// Status shown while the startup library load runs on a worker; replaced
/// with the summary once the load lands (unless something else said
/// something in between).
const LOADING_LIBRARY_STATUS: &str = "Loading cached library…";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct IgnoredRepairIssue {
    beatmapset_id: Option<i64>,
    beatmap_id: Option<i64>,
    beatmap_file: String,
    message: String,
}

impl RepairIgnoreStore {
    fn ignores(&self, map: &LocalBeatmap, issue: &local::RepairIssue) -> bool {
        if issue.severity != RepairSeverity::MissingRequiredFile {
            return false;
        }

        let file = map
            .path
            .file_name()
            .and_then(|file| file.to_str())
            .unwrap_or_default();

        self.entries.iter().any(|entry| {
            entry.beatmapset_id == map.beatmapset_id
                && entry.beatmap_id == map.beatmap_id
                && entry.beatmap_file == file
                && entry.message == issue.message
        })
    }
}

impl MapManagerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        ui::apply_theme(&cc.egui_ctx);

        let osu_root = default_osu_root()
            .map(|path| display_prefilled_path(&path))
            .unwrap_or_default();
        let songs_dir = if osu_root.is_empty() {
            String::new()
        } else {
            format!("{osu_root}\\Songs")
        };
        let loaded_root = derive_osu_root(&songs_dir);
        let repair_ignores = load_repair_ignores(&osu_root).unwrap_or_default();
        let oauth_session = osu_oauth::load_oauth_session(&osu_root);
        let oauth_status = if oauth_session.is_some() {
            "Signed in with osu! (token loaded from disk)".to_owned()
        } else {
            "Not signed in with osu!".to_owned()
        };
        let filters = BeatmapFilters::with_full_ranges();
        // Parsing the cached library takes seconds at 100k maps, and the
        // window must paint first: the load runs on a worker and lands via
        // `poll_scan_cache_load`.
        let scan_cache_rx = if osu_root.is_empty() {
            None
        } else {
            let (tx, rx) = mpsc::channel();
            let root_for_cache = osu_root.clone();
            std::thread::spawn(move || {
                let scan = load_scan_cache(&root_for_cache)
                    .ok()
                    .flatten()
                    .map(Arc::new);
                let _ = tx.send((root_for_cache, scan));
            });
            Some(rx)
        };
        let auto_collections =
            collection::AutoCollectionStore::load(&auto_collections_path(&osu_root));

        let (background_load_tx, background_load_rx) = mpsc::channel();

        let initial_status = if scan_cache_rx.is_some() {
            LOADING_LIBRARY_STATUS.to_owned()
        } else {
            "Ready".to_owned()
        };

        let mut app = Self {
            app_logo: app_icon::header_texture(&cc.egui_ctx),
            active_tab: AppTab::Library,
            filters,
            toasts: Vec::new(),
            name_dialog: None,
            auto_rules_dirty: false,
            scroll_to_inspected: false,
            songs_dir_editing: songs_dir.is_empty(),
            songs_dir,
            loaded_root,
            collection_name: "osu-map-manager".to_owned(),
            collections: Vec::new(),
            selected_collection_index: None,
            collection_missing_hashes: Vec::new(),
            collection_notice: None,
            oauth_session,
            oauth_status,
            oauth_pending_url: None,
            is_signing_in: false,
            selected_maps: Vec::new(),
            selected_md5s: BTreeSet::new(),
            filtered_map_indexes: Vec::new(),
            filtered_cache_key: FilteredCacheKey {
                filters: BeatmapFilters::default(),
                generation: u64::MAX,
                map_count: usize::MAX,
            },
            filtered_pos_by_map_index: HashMap::new(),
            md5_to_map_index: HashMap::new(),
            md5_index_generation: u64::MAX,
            md5_index_built_len: 0,
            backup_info_cache_path: None,
            backup_info_cache_file: None,
            backup_info_cached: None,
            collection_contents_key: (None, u64::MAX),
            collection_contents_cache: BTreeMap::new(),
            auto_collections,
            last_scan_md5s: HashSet::new(),
            auto_match_cache_key: (BeatmapFilters::default(), 0),
            auto_match_cache_count: None,
            scan_generation: 0,
            repair_jobs_cache: Vec::new(),
            repair_jobs_cache_key: String::new(),
            repair_jobs_last_rebuild: Instant::now(),
            scan: None,
            cache_save_rx: None,
            scan_cache_rx,
            is_scanning: false,
            is_repairing: false,
            skip_parse_timeouts: false,
            skip_parse_errors: false,
            // Permanent deletes start opted out: the user ticks what goes.
            delete_taiko: false,
            delete_catch: false,
            delete_mania: false,
            scanned_maps: 0,
            scan_total: 0,
            matched_maps: 0,
            star_parse_error: None,
            repair_progress: String::new(),
            repair_total: 0,
            repair_done: 0,
            repair_successes: 0,
            repair_failures: 0,
            repair_log: Vec::new(),
            repair_touched_folders: BTreeSet::new(),
            repair_ignores,
            outdated_sets: Vec::new(),
            is_checking_updates: false,
            update_check_pause: None,
            update_check_cancel: None,
            update_check_done: 0,
            update_check_total: 0,
            update_check_uncheckable: 0,
            update_unavailable: 0,
            update_skipped: 0,
            update_check_db_note: None,
            update_check_status: String::new(),
            is_updating: false,
            update_pause: None,
            update_cancel: None,
            update_progress: String::new(),
            update_total: 0,
            update_done: 0,
            update_successes: 0,
            update_failures: 0,
            update_log: Vec::new(),
            update_touched_folders: BTreeSet::new(),
            expanded_map_md5: None,
            delete_confirmation: None,
            background_preview_path: None,
            background_preview: None,
            background_preview_error: None,
            background_load_tx,
            background_load_rx,
            background_in_flight: HashSet::new(),
            background_cache: HashMap::new(),
            background_cache_order: Vec::new(),
            audio_backend: None,
            audio_player: None,
            audio_volume: 0.8,
            status: initial_status,
            scan_rx: None,
            scan_cancel: None,
            repair_rx: None,
            oauth_rx: None,
            update_check_rx: None,
            update_rx: None,
            app_update_rx: None,
            app_update_window_open: false,
            app_update_checking: false,
            app_update_background_check: false,
            app_update_status: String::new(),
            app_update_release: None,
            app_update_up_to_date: false,
            app_update_downloading: false,
            app_update_downloaded: 0,
            app_update_total: None,
            app_update_installing: false,
            app_update_error: None,
            shrink_reports: Vec::new(),
            shrink_options: shrink::ShrinkOptions::default(),
            shrink_probe_cache: HashMap::new(),
            is_analyzing: false,
            analysis_done: 0,
            analysis_total: 0,
            analysis_rx: None,
            analysis_cancel: None,
            analysis_pause: None,
            is_shrinking: false,
            shrink_progress: String::new(),
            shrink_total_assets: 0,
            shrink_done_assets: 0,
            shrink_saved_bytes: 0,
            shrink_successes: 0,
            shrink_failures: 0,
            shrink_log: Vec::new(),
            shrink_rx: None,
            shrink_cancel: None,
            shrink_pause: None,
            shrink_touched_folders: BTreeSet::new(),
            shrink_backups: Vec::new(),
            extras_image_bytes: None,
            extras_image_ext: None,
            extras_image_name: None,
            extras_image_texture: None,
            extras_image_size: None,
            extras_image_rx: None,
            extras_running: false,
            extras_progress: String::new(),
            extras_folders_done: 0,
            extras_folders_total: 0,
            extras_files_replaced: 0,
            extras_files_cached: 0,
            extras_files_skipped: 0,
            extras_successes: 0,
            extras_failures: 0,
            extras_log: Vec::new(),
            extras_rx: None,
            extras_cancel: None,
            extras_touched_folders: BTreeSet::new(),
            extras_last_job: None,
            extras_last_job_loaded: false,
            extras_rolling_back: false,
            rollback_progress: String::new(),
            rollback_folders_done: 0,
            rollback_folders_total: 0,
            rollback_restored: 0,
            rollback_successes: 0,
            rollback_failures: 0,
            rollback_rx: None,
            rollback_cancel: None,
            rollback_touched_folders: BTreeSet::new(),
            skin_editor: SkinEditorState::new(),
        };
        app.load_collections();
        if looks_like_lazer_root(&osu_root) {
            app.status = LAZER_ROOT_WARNING.to_owned();
        }
        app.start_app_update_background_check();
        app
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        self.poll_background_load(ctx);
        self.poll_extras(ctx);
        self.poll_extras_rollback();
        self.poll_app_update();
        self.poll_cache_save();
        self.poll_scan_cache_load();
        if let Some(rx) = self.scan_rx.take() {
            let mut keep_rx = true;
            let mut disconnected = false;
            loop {
                let event = match rx.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                };
                match event {
                    ScanEvent::Started {
                        total_osu_files,
                        star_parse_error,
                    } => {
                        self.scan = Some(Arc::new(LibraryScan::default()));
                        self.expanded_map_md5 = None;
                        self.clear_background_preview();
                        self.selected_maps.clear();
                        self.selected_md5s.clear();
                        self.invalidate_scan_caches();
                        self.is_scanning = true;
                        self.scanned_maps = 0;
                        self.scan_total = total_osu_files;
                        self.matched_maps = 0;
                        self.star_parse_error = star_parse_error;
                        self.status = scan_progress_status(
                            self.scanned_maps,
                            self.scan_total,
                            self.matched_maps,
                        );
                    }
                    ScanEvent::Map {
                        map,
                        file_len,
                        file_mtime_secs,
                        issues,
                    } => {
                        if self.scan_cancel.is_none() {
                            continue;
                        }
                        self.scanned_maps += 1;
                        if matches_visible_filters(&self.filters, &map) {
                            self.matched_maps += 1;
                        }
                        let visible_issues = issues
                            .into_iter()
                            .filter(|issue| !self.repair_ignores.ignores(&map, issue))
                            .collect::<Vec<_>>();
                        if let Some(scan) = &mut self.scan {
                            let scan = Arc::make_mut(scan);
                            scan.file_meta
                                .insert(map.path.clone(), (file_len, file_mtime_secs));
                            scan.problems.extend(visible_issues);
                            scan.maps.push(*map);
                        }
                        self.status = scan_progress_status(
                            self.scanned_maps,
                            self.scan_total,
                            self.matched_maps,
                        );
                    }
                    ScanEvent::Problem { issue } => {
                        if let Some(scan) = &mut self.scan {
                            Arc::make_mut(scan).problems.push(issue);
                        }
                    }
                    ScanEvent::Finished { sets } => {
                        self.is_scanning = false;
                        self.scan_cancel = None;
                        self.scan_generation += 1;
                        let ignore_missing_backgrounds =
                            self.repair_ignores.ignore_missing_backgrounds;
                        let cache_root = self.osu_root();
                        if let Some(scan) = &mut self.scan {
                            Arc::make_mut(scan).sets = sets;
                            let matching_maps = scan
                                .maps
                                .iter()
                                .filter(|map| matches_visible_filters(&self.filters, map))
                                .count();
                            let repair_issues =
                                visible_problems(&scan.problems, ignore_missing_backgrounds)
                                    .count();
                            self.status = format!(
                                "Scan complete: {} matching maps from {} scanned maps, {} sets, {}",
                                matching_maps,
                                scan.maps.len(),
                                scan.sets.len(),
                                plural(repair_issues, "repair issue", "repair issues")
                            );
                            // The scan is complete and immutable now: hand
                            // the Arc to a worker so the multi-second
                            // serialize+write never blocks the UI. Failures
                            // report through `cache_save_rx`.
                            let (cache_err_tx, cache_err_rx) = mpsc::channel();
                            self.cache_save_rx = Some(cache_err_rx);
                            let snapshot = Arc::clone(scan);
                            std::thread::spawn(move || {
                                if let Err(err) = save_scan_cache(&cache_root, &snapshot) {
                                    let _ = cache_err_tx.send(format!("{err:#}"));
                                }
                            });
                        } else {
                            self.status = "Scan complete".to_owned();
                        }
                        // Auto-add freshly discovered maps to every enabled
                        // collection, then refresh the "seen" baseline so the
                        // next scan diffs against this one.
                        if self
                            .auto_collections
                            .collections
                            .values()
                            .any(|config| config.enabled)
                        {
                            let new_maps = self
                                .scan
                                .as_ref()
                                .map(|scan| {
                                    scan.maps
                                        .iter()
                                        .filter(|map| !map.md5.is_empty())
                                        .filter(|map| !self.last_scan_md5s.contains(&map.md5))
                                        .cloned()
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            self.auto_add_new_maps(&new_maps);
                        }
                        self.last_scan_md5s = scan_md5_baseline(self.scan.as_deref());
                        keep_rx = false;
                    }
                    ScanEvent::Stopped { sets } => {
                        self.is_scanning = false;
                        self.scan_cancel = None;
                        self.scan_generation += 1;
                        let ignore_missing_backgrounds =
                            self.repair_ignores.ignore_missing_backgrounds;
                        if let Some(scan) = &mut self.scan {
                            Arc::make_mut(scan).sets = sets;
                            let matching_maps = scan
                                .maps
                                .iter()
                                .filter(|map| matches_visible_filters(&self.filters, map))
                                .count();
                            let repair_issues =
                                visible_problems(&scan.problems, ignore_missing_backgrounds)
                                    .count();
                            self.status = format!(
                                "Scan stopped: {} matching maps from {} scanned maps, {} sets, {}",
                                matching_maps,
                                scan.maps.len(),
                                scan.sets.len(),
                                plural(repair_issues, "repair issue", "repair issues")
                            );
                        } else {
                            self.status = "Scan stopped".to_owned();
                        }
                        keep_rx = false;
                    }
                    ScanEvent::Failed { message } => {
                        self.is_scanning = false;
                        self.scan_cancel = None;
                        self.status = format!("Scan failed: {message}");
                        keep_rx = false;
                    }
                }
            }

            if keep_rx {
                if disconnected {
                    self.is_scanning = false;
                    self.scan_cancel = None;
                    self.status = "Scan worker disconnected".to_owned();
                } else {
                    self.scan_rx = Some(rx);
                }
            }
        }

        if let Some(rx) = self.repair_rx.take() {
            let mut keep_rx = true;
            let mut disconnected = false;
            loop {
                let event = match rx.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                };
                match event {
                    RepairEvent::Started { total } => {
                        self.is_repairing = true;
                        self.repair_total = total;
                        self.repair_done = 0;
                        self.repair_successes = 0;
                        self.repair_failures = 0;
                        self.repair_log.clear();
                        self.repair_touched_folders.clear();
                        self.repair_progress = format!(
                            "Preparing to repair {}",
                            plural(total, "beatmapset", "beatmapsets")
                        );
                        self.status = self.repair_progress.clone();
                    }
                    RepairEvent::Opening {
                        beatmapset_id,
                        index,
                        total,
                    } => {
                        self.upsert_repair_log(
                            beatmapset_id,
                            RepairLogStatus::InProgress,
                            format!("Downloading {index}/{total}"),
                        );
                        self.repair_progress =
                            format!("Downloading repair {index}/{total}: set {beatmapset_id}");
                        self.status = self.repair_progress.clone();
                    }
                    RepairEvent::Repaired {
                        beatmapset_id,
                        folders,
                        restored_files,
                        download_source,
                        ignored_after_success,
                    } => {
                        self.repair_done += 1;
                        self.repair_successes += 1;
                        self.repair_touched_folders.extend(folders.clone());
                        let folder_count = folders.len();
                        let ignored_count = self.add_repair_ignores(ignored_after_success);
                        let restored = if restored_files.is_empty() {
                            "no missing files remained".to_owned()
                        } else {
                            format!("restored {}", restored_files.join(", "))
                        };
                        self.upsert_repair_log(
                            beatmapset_id,
                            RepairLogStatus::Success,
                            format!(
                                "Repaired {} via {download_source}; {restored}; ignored {}",
                                plural(folder_count, "folder", "folders"),
                                plural(
                                    ignored_count,
                                    "missing background issue",
                                    "missing background issues"
                                )
                            ),
                        );
                        self.repair_progress = format!(
                            "Repaired set {beatmapset_id} in {}",
                            plural(folder_count, "folder", "folders")
                        );
                        self.status = self.repair_progress.clone();
                    }
                    RepairEvent::Failed {
                        beatmapset_id,
                        message,
                    } => {
                        self.repair_done += 1;
                        self.repair_failures += 1;
                        self.upsert_repair_log(
                            beatmapset_id,
                            RepairLogStatus::Failed,
                            message.clone(),
                        );
                        self.repair_progress =
                            format!("Repair failed for set {beatmapset_id}: {message}");
                        self.status = self.repair_progress.clone();
                    }
                    RepairEvent::Finished => {
                        self.is_repairing = false;
                        self.status = format!(
                            "Repair finished: {} succeeded, {} failed out of {}",
                            self.repair_successes, self.repair_failures, self.repair_total
                        );
                        let touched = std::mem::take(&mut self.repair_touched_folders);
                        if !touched.is_empty() {
                            self.prune_scan_folders(&touched);
                            self.status.push_str("; rescanning repaired files");
                        }
                        keep_rx = false;
                        if !touched.is_empty() && !self.is_scanning {
                            self.start_scan();
                        }
                    }
                }
            }

            if keep_rx {
                if disconnected {
                    self.is_repairing = false;
                    self.status = "Repair worker disconnected".to_owned();
                } else {
                    self.repair_rx = Some(rx);
                }
            }
        }

        if let Some(rx) = self.analysis_rx.take() {
            let mut keep_rx = true;
            let mut disconnected = false;
            loop {
                let event = match rx.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                };
                match event {
                    ShrinkAnalysisEvent::Started { sets } => {
                        self.analysis_total = sets;
                        self.analysis_done = 0;
                        self.status =
                            format!("Checking {}…", plural(sets, "set folder", "set folders"));
                    }
                    ShrinkAnalysisEvent::Report { report } => {
                        self.analysis_done += 1;
                        self.shrink_reports.push(report);
                        self.status = format!(
                            "Checked {}/{}…",
                            self.analysis_done,
                            plural(self.analysis_total, "set folder", "set folders")
                        );
                    }
                    ShrinkAnalysisEvent::Finished { cache } => {
                        self.is_analyzing = false;
                        self.shrink_probe_cache = cache;
                        let stopped = self
                            .analysis_cancel
                            .as_ref()
                            .is_some_and(|flag| flag.load(Ordering::Relaxed));
                        // Biggest savings first.
                        self.shrink_reports
                            .sort_by_key(|r| std::cmp::Reverse(r.est_saved()));
                        let (total_in, total_est, items) = shrink::summarize(&self.shrink_reports);
                        let saved = total_in.saturating_sub(total_est);
                        self.status = format!(
                            "Analysis {}: {}, {} shrinkable, est. {} → {} (saves ~{})",
                            if stopped {
                                "stopped (partial results)"
                            } else {
                                "done"
                            },
                            plural(self.shrink_reports.len(), "set", "sets"),
                            plural(items, "file", "files"),
                            shrink::human_bytes(total_in),
                            shrink::human_bytes(total_est),
                            shrink::human_bytes(saved),
                        );
                        keep_rx = false;
                    }
                }
            }
            if keep_rx {
                if disconnected {
                    self.is_analyzing = false;
                    self.status = "Analysis worker disconnected".to_owned();
                } else {
                    self.analysis_rx = Some(rx);
                }
            }
        }

        if let Some(rx) = self.shrink_rx.take() {
            let mut keep_rx = true;
            let mut disconnected = false;
            loop {
                let event = match rx.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                };
                match event {
                    ShrinkEvent::Started { sets, assets } => {
                        self.is_shrinking = true;
                        self.shrink_total_assets = assets;
                        self.shrink_done_assets = 0;
                        self.shrink_saved_bytes = 0;
                        self.shrink_successes = 0;
                        self.shrink_failures = 0;
                        self.shrink_log.clear();
                        self.shrink_touched_folders.clear();
                        self.shrink_progress = format!(
                            "Shrinking {} in {}",
                            plural(assets, "file", "files"),
                            plural(sets, "set", "sets")
                        );
                        self.status = self.shrink_progress.clone();
                    }
                    ShrinkEvent::SetStarted { label } => {
                        self.shrink_progress = format!(
                            "Shrinking {}/{} files… {label}",
                            self.shrink_done_assets, self.shrink_total_assets
                        );
                        self.status = self.shrink_progress.clone();
                    }
                    ShrinkEvent::AssetDone { saved } => {
                        self.shrink_done_assets += 1;
                        self.shrink_saved_bytes += saved;
                    }
                    ShrinkEvent::SetDone {
                        folder,
                        saved,
                        backup,
                    } => {
                        self.shrink_successes += 1;
                        self.shrink_touched_folders.insert(folder.clone());
                        let label = folder
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("set")
                            .to_owned();
                        if let Some(zip) = backup {
                            self.shrink_backups.push(ShrinkBackupRecord { zip, folder });
                        }
                        self.upsert_shrink_log(
                            label,
                            RepairLogStatus::Success,
                            format!("saved {}", shrink::human_bytes(saved)),
                        );
                    }
                    ShrinkEvent::SetFailed { folder, message } => {
                        self.shrink_failures += 1;
                        self.shrink_touched_folders.insert(folder.clone());
                        let label = folder
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("set")
                            .to_owned();
                        self.upsert_shrink_log(label, RepairLogStatus::Failed, message.clone());
                        self.shrink_progress = format!("Failed: {message}");
                        self.status = self.shrink_progress.clone();
                    }
                    ShrinkEvent::Finished { saved, elapsed_s } => {
                        self.is_shrinking = false;
                        let cancelled = self
                            .shrink_cancel
                            .as_ref()
                            .is_some_and(|flag| flag.load(Ordering::Relaxed));
                        self.status = format!(
                            "Shrink {} in {:.0}s: {} ok, {} failed, saved {} — rescanning",
                            if cancelled { "cancelled" } else { "finished" },
                            elapsed_s,
                            plural(self.shrink_successes, "set", "sets"),
                            plural(self.shrink_failures, "set", "sets"),
                            shrink::human_bytes(saved),
                        );
                        let touched = std::mem::take(&mut self.shrink_touched_folders);
                        if !touched.is_empty() {
                            self.prune_scan_folders(&touched);
                        }
                        // Reports are stale now (assets changed size).
                        self.shrink_reports.clear();
                        keep_rx = false;
                        if !touched.is_empty() && !self.is_scanning {
                            self.start_scan();
                        }
                    }
                }
            }
            if keep_rx {
                if disconnected {
                    self.is_shrinking = false;
                    self.status = "Shrink worker disconnected".to_owned();
                } else {
                    self.shrink_rx = Some(rx);
                }
            }
        }

        if let Some(rx) = self.oauth_rx.take() {
            match rx.try_recv() {
                Ok(result) => {
                    self.is_signing_in = false;
                    self.oauth_pending_url = None;
                    match result {
                        Ok(session) => {
                            self.oauth_session = Some(session.clone());
                            if let Err(err) =
                                osu_oauth::save_oauth_session(&self.osu_root(), &session)
                            {
                                self.oauth_status =
                                    format!("Signed in, but saving the session failed: {err:#}");
                            } else {
                                self.oauth_status =
                                    "Signed in with osu! (downloads use the official osu! API)"
                                        .to_owned();
                            }
                            self.status = self.oauth_status.clone();
                        }
                        Err(err) => {
                            self.oauth_status = format!("osu! sign-in failed: {err:#}");
                            self.status = self.oauth_status.clone();
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.oauth_rx = Some(rx);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.is_signing_in = false;
                    self.oauth_status = "osu! sign-in was cancelled".to_owned();
                }
            }
        }

        if let Some(rx) = self.update_check_rx.take() {
            let mut keep_rx = true;
            let mut disconnected = false;
            loop {
                let event = match rx.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                };
                match event {
                    UpdateCheckEvent::Started {
                        total,
                        uncheckable,
                        db_skipped,
                        db_note,
                    } => {
                        self.is_checking_updates = true;
                        self.update_check_done = 0;
                        self.update_check_total = total;
                        self.update_check_uncheckable = uncheckable;
                        self.update_unavailable = 0;
                        self.update_skipped = db_skipped;
                        self.update_check_db_note = db_note;
                        self.outdated_sets.clear();
                        if db_skipped > 0 {
                            self.update_log.push(RepairLogEntry {
                                beatmapset_id: 0,
                                status: RepairLogStatus::Skipped,
                                message: format!(
                                    "{} ranked/approved/qualified/loved sets \
                                     skipped locally via osu!.db",
                                    db_skipped
                                ),
                            });
                        }
                        self.update_check_status = format!(
                            "Checking {} against osu!web",
                            plural(total, "beatmapset", "beatmapsets")
                        );
                        self.status = self.update_check_status.clone();
                    }
                    UpdateCheckEvent::Checked { done, total } => {
                        self.update_check_done = done;
                        self.update_check_status = format!(
                            "Checked {done}/{total}, {} outdated",
                            self.outdated_sets.len()
                        );
                        self.status = self.update_check_status.clone();
                    }
                    UpdateCheckEvent::Found(set) => {
                        upsert_log(
                            &mut self.update_log,
                            set.beatmapset_id,
                            RepairLogStatus::InProgress,
                            format!(
                                "{} of {} diffs outdated",
                                set.outdated_count(),
                                set.total_checked()
                            ),
                        );
                        self.outdated_sets.push(set);
                    }
                    UpdateCheckEvent::Skipped {
                        beatmapset_id,
                        reason,
                    } => {
                        self.update_skipped += 1;
                        upsert_log(
                            &mut self.update_log,
                            beatmapset_id,
                            RepairLogStatus::Skipped,
                            reason,
                        );
                    }
                    UpdateCheckEvent::Unavailable {
                        beatmapset_id,
                        reason,
                    } => {
                        self.update_unavailable += 1;
                        if let Some(set_id) = beatmapset_id {
                            upsert_log(
                                &mut self.update_log,
                                set_id,
                                RepairLogStatus::Failed,
                                reason,
                            );
                        }
                    }
                    UpdateCheckEvent::Finished => {
                        self.is_checking_updates = false;
                        self.update_check_status = format!(
                            "Update check finished: {} outdated out of {} checked ({} unavailable, {} skipped, {} uncheckable)",
                            self.outdated_sets.len(),
                            self.update_check_total,
                            self.update_unavailable,
                            self.update_skipped,
                            self.update_check_uncheckable
                        );
                        self.status = self.update_check_status.clone();
                        keep_rx = false;
                    }
                }
            }

            if keep_rx {
                if disconnected {
                    self.is_checking_updates = false;
                    self.status = "Update check worker disconnected".to_owned();
                } else {
                    self.update_check_rx = Some(rx);
                }
            }
        }

        if let Some(rx) = self.update_rx.take() {
            let mut keep_rx = true;
            let mut disconnected = false;
            loop {
                let event = match rx.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                };
                match event {
                    UpdateEvent::Started { total } => {
                        self.is_updating = true;
                        self.update_total = total;
                        self.update_done = 0;
                        self.update_successes = 0;
                        self.update_failures = 0;
                        self.update_touched_folders.clear();
                        self.update_progress = format!(
                            "Preparing to update {}",
                            plural(total, "beatmapset", "beatmapsets")
                        );
                        self.status = self.update_progress.clone();
                    }
                    UpdateEvent::Opening {
                        beatmapset_id,
                        index,
                        total,
                    } => {
                        upsert_log(
                            &mut self.update_log,
                            beatmapset_id,
                            RepairLogStatus::InProgress,
                            format!("Downloading {index}/{total}"),
                        );
                        self.update_progress =
                            format!("Downloading update {index}/{total}: set {beatmapset_id}");
                        self.status = self.update_progress.clone();
                    }
                    UpdateEvent::Updated {
                        beatmapset_id,
                        folders,
                        written,
                        removed,
                        download_source,
                        checksum_note,
                    } => {
                        self.update_done += 1;
                        self.update_successes += 1;
                        self.update_touched_folders.extend(folders.clone());
                        // A checksum note means the set installed cleanly but
                        // some difficulties still disagree with osu!web — the
                        // user should re-check later rather than see a hard
                        // failure for content the server itself served.
                        let mut message = format!(
                            "Updated via {download_source}: {} written, {} removed upstream",
                            plural(written, "file", "files"),
                            removed
                        );
                        if let Some(note) = &checksum_note {
                            message.push_str(&format!(" — {note}"));
                        }
                        upsert_log(
                            &mut self.update_log,
                            beatmapset_id,
                            RepairLogStatus::Success,
                            message,
                        );
                        self.update_progress = format!("Updated set {beatmapset_id}");
                        self.status = self.update_progress.clone();
                    }
                    UpdateEvent::Failed {
                        beatmapset_id,
                        message,
                    } => {
                        self.update_done += 1;
                        self.update_failures += 1;
                        upsert_log(
                            &mut self.update_log,
                            beatmapset_id,
                            RepairLogStatus::Failed,
                            message.clone(),
                        );
                        self.update_progress =
                            format!("Update failed for set {beatmapset_id}: {message}");
                        self.status = self.update_progress.clone();
                    }
                    UpdateEvent::Finished => {
                        self.is_updating = false;
                        self.outdated_sets.retain(|set| {
                            !self.update_log.iter().any(|entry| {
                                entry.beatmapset_id == set.beatmapset_id
                                    && matches!(entry.status, RepairLogStatus::Success)
                            })
                        });
                        self.status = format!(
                            "Update finished: {} succeeded, {} failed out of {}",
                            self.update_successes, self.update_failures, self.update_total
                        );
                        let touched = std::mem::take(&mut self.update_touched_folders);
                        if !touched.is_empty() {
                            self.prune_scan_folders(&touched);
                            self.status.push_str("; rescanning updated files");
                        }
                        keep_rx = false;
                        if !touched.is_empty() && !self.is_scanning {
                            self.start_scan();
                        }
                    }
                }
            }

            if keep_rx {
                if disconnected {
                    self.is_updating = false;
                    self.status = "Update worker disconnected".to_owned();
                } else {
                    self.update_rx = Some(rx);
                }
            }
        }
    }

    fn poll_background_load(&mut self, ctx: &egui::Context) {
        // Drain every completed decode (current preview plus prefetches) so a
        // burst of finished workers cannot stall behind a single try_recv.
        loop {
            match self.background_load_rx.try_recv() {
                Ok((path, result)) => {
                    self.background_in_flight.remove(&path);
                    match result {
                        Ok(image) => {
                            let texture = ctx.load_texture(
                                format!("map-background:{}", path.display()),
                                image,
                                egui::TextureOptions::LINEAR,
                            );
                            self.cache_background(path.clone(), texture.clone());
                            if self.background_preview_path.as_deref() == Some(&path) {
                                self.background_preview = Some(texture);
                                self.background_preview_error = None;
                            }
                        }
                        Err(_) => {
                            if self.background_preview_path.as_deref() == Some(&path) {
                                // Kept short on purpose: the underlying cause
                                // (unreadable/corrupt image) is not actionable
                                // in-app, and the long chain-typed error with
                                // the full path overflows the preview box.
                                self.background_preview_error =
                                    Some("Could not load background".to_owned());
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
    }

    fn start_scan(&mut self) {
        if self.is_scanning {
            self.status = "A scan is already running".to_owned();
            return;
        }

        let songs_dir = expand_prefilled_path(&self.songs_dir);
        // The Songs folder is the single source of truth: when it points at a
        // different install, reload the per-library state (as picking a new
        // osu! root used to do).
        self.sync_library_state();
        let root = self.osu_root();
        let osu_root = (!root.trim().is_empty()).then(|| expand_prefilled_path(&root));
        let cached_scan = self.scan.clone();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let mut skip_issue_kinds = BTreeSet::new();
        if self.skip_parse_timeouts {
            skip_issue_kinds.insert("parse_timeout".to_owned());
        }
        if self.skip_parse_errors {
            skip_issue_kinds.insert("parse_error".to_owned());
        }
        self.scanned_maps = 0;
        self.scan_total = 0;
        self.matched_maps = 0;
        self.status = scan_progress_status(self.scanned_maps, self.scan_total, self.matched_maps);
        std::thread::spawn(move || {
            local::scan_songs_dir_streaming(
                songs_dir,
                osu_root,
                cached_scan,
                worker_cancel,
                skip_issue_kinds,
                tx,
            );
        });
        self.scan_cancel = Some(cancel);
        self.scan_rx = Some(rx);
        self.background_cache.clear();
        self.background_cache_order.clear();
        self.background_in_flight.clear();
    }

    fn stop_scan(&mut self) {
        if let Some(cancel) = &self.scan_cancel {
            cancel.store(true, Ordering::Relaxed);
            // Leave `is_scanning` set until the worker answers with `Stopped`:
            // clearing it here would let a second scan start while the first
            // worker is still alive. Repeated clicks are idempotent.
            self.status = format!(
                "Scan stop requested: {}/{} maps read, {} match current filters",
                self.scanned_maps, self.scan_total, self.matched_maps
            );
        }
    }

    /// Records a collection action's outcome so it can be shown as an inline
    /// card on the Collections page (the bottom status bar alone was too easy
    /// to miss for the app's most important feedback).
    fn set_collection_notice(&mut self, ok: bool, message: String) {
        self.status = message.clone();
        self.toast(
            if ok {
                ui::NoticeKind::Success
            } else {
                ui::NoticeKind::Error
            },
            message.clone(),
        );
        self.collection_notice = Some(CollectionNotice { ok, message });
    }

    /// Shows a transient result bubble on whatever page is open.
    fn toast(&mut self, kind: ui::NoticeKind, text: impl Into<String>) {
        self.toasts.push(ui::Toast {
            text: text.into(),
            kind,
            shown_at: Instant::now(),
        });
    }

    /// Renames a stored collection in place, keeping its maps. Distinct from
    /// "Save collection", which always writes the *current selection*.
    fn rename_collection(&mut self, old: &str, new: &str) {
        let new = new.trim();
        if new.is_empty() || new == old {
            return;
        }
        let Some(path) = self.collection_db_path() else {
            self.set_collection_notice(false, "Set your Songs folder first".to_owned());
            return;
        };
        let mut db = match collection::load_collection_db(&path) {
            Ok(db) => db,
            Err(err) => {
                self.set_collection_notice(
                    false,
                    format!("Rename failed: could not read collection.db ({err:#})"),
                );
                return;
            }
        };
        let fingerprint = collection_db_fingerprint(&path);
        if db
            .collections
            .iter()
            .any(|collection| collection.name == new)
        {
            self.set_collection_notice(
                false,
                format!("A collection named \"{new}\" already exists"),
            );
            return;
        }
        let Some(entry) = db
            .collections
            .iter_mut()
            .find(|collection| collection.name == old)
        else {
            self.set_collection_notice(false, format!("Collection not found: {old}"));
            return;
        };
        entry.name = new.to_owned();
        match write_collection_db_checked(&path, &db, fingerprint) {
            Ok(true) => {
                self.set_collection_notice(true, format!("Renamed \"{old}\" to \"{new}\""));
                // Auto-add settings are keyed by collection name — move them
                // along with the rename.
                if let Some(config) = self.auto_collections.collections.remove(old) {
                    self.auto_collections
                        .collections
                        .insert(new.to_owned(), config);
                    self.save_auto_collections();
                }
                self.load_collections();
                self.selected_collection_index = self
                    .collections
                    .iter()
                    .position(|collection| collection.name == new);
                self.collection_name = new.to_owned();
            }
            Ok(false) => self.set_collection_notice(false, COLLECTION_DB_CHANGED_NOTE.to_owned()),
            Err(err) => self.set_collection_notice(false, format!("Rename failed: {err:#}")),
        }
    }

    fn create_collection(&mut self, name: &str) {
        let Some(path) = self.collection_db_path() else {
            self.set_collection_notice(false, "Set your Songs folder first".to_owned());
            return;
        };
        match collection::create_collection(&path, name) {
            Ok(()) => {
                self.set_collection_notice(true, format!("Created empty collection \"{name}\""));
                self.load_collections();
                self.selected_collection_index = self
                    .collections
                    .iter()
                    .position(|collection| collection.name == name);
            }
            Err(err) => {
                self.set_collection_notice(false, format!("Create collection failed: {err:#}"))
            }
        }
    }

    fn add_selected_to_collection(&mut self, name: &str) {
        if self.selected_maps.is_empty() && self.selected_md5s.is_empty() {
            self.set_collection_notice(
                false,
                "Select at least one map before adding to a collection".to_owned(),
            );
            return;
        }

        let Some(path) = self.collection_db_path() else {
            self.set_collection_notice(false, "Set your Songs folder first".to_owned());
            return;
        };
        let mut hashes = self
            .selected_maps
            .iter()
            .map(|map| map.md5.clone())
            .collect::<Vec<_>>();
        for hash in &self.collection_missing_hashes {
            if self.selected_md5s.contains(hash) && !hashes.iter().any(|h| h == hash) {
                hashes.push(hash.clone());
            }
        }

        match collection::add_to_collection(&path, name, &hashes) {
            Ok(()) => {
                self.set_collection_notice(
                    true,
                    format!(
                        "Added {} {} to \"{name}\"",
                        hashes.len(),
                        if hashes.len() == 1 { "map" } else { "maps" }
                    ),
                );
                self.load_collections();
            }
            Err(err) => {
                self.set_collection_notice(false, format!("Add to collection failed: {err:#}"))
            }
        }
    }

    /// Appends the scan's newly discovered maps to every auto-add collection
    /// whose filters they match, then reloads the collection list. Runs on
    /// the UI thread right after a scan finishes — the same place the manual
    /// collection flows write `collection.db`.
    fn auto_add_new_maps(&mut self, new_maps: &[LocalBeatmap]) {
        let Some(path) = self.collection_db_path() else {
            return;
        };
        let enabled = self
            .auto_collections
            .collections
            .iter()
            .filter(|(_, config)| config.enabled)
            .map(|(name, config)| (name.clone(), config.clone()))
            .collect::<Vec<_>>();
        let mut summaries = Vec::new();
        for (name, config) in &enabled {
            let hashes = new_maps
                .iter()
                .filter(|map| config.filters.matches_local(map))
                .map(|map| map.md5.clone())
                .collect::<Vec<_>>();
            if hashes.is_empty() {
                continue;
            }
            match collection::add_to_collection(&path, name, &hashes) {
                Ok(()) => summaries.push(format!("\"{name}\": {}", hashes.len())),
                Err(err) => self.set_collection_notice(
                    false,
                    format!("Auto-add to \"{name}\" failed: {err:#}"),
                ),
            }
        }
        if summaries.is_empty() {
            return;
        }
        self.load_collections();
        self.set_collection_notice(
            true,
            format!(
                "Auto-added new maps matching filters — {}",
                summaries.join(", ")
            ),
        );
    }

    /// Persists the auto-add sidecar. Failures surface as a collection
    /// notice; the collections page is the only editor, so that is where
    /// they are visible.
    fn save_auto_collections(&mut self) {
        let path = auto_collections_path(&self.osu_root());
        if let Err(err) = self.auto_collections.save(&path) {
            self.set_collection_notice(false, format!("Saving auto-add settings failed: {err:#}"));
        }
    }

    /// Manual backfill for an auto-add collection: adds every library map
    /// matching its filters right now. `add_to_collection` dedups, so maps
    /// already in the collection are untouched.
    fn add_all_matching_to_collection(&mut self, name: &str) {
        let Some(config) = self.auto_collections.collections.get(name).cloned() else {
            return;
        };
        let Some(path) = self.collection_db_path() else {
            self.set_collection_notice(false, "Set your Songs folder first".to_owned());
            return;
        };
        let Some(scan) = &self.scan else {
            self.set_collection_notice(false, "Scan your library first".to_owned());
            return;
        };
        let hashes = scan
            .maps
            .iter()
            .filter(|map| !map.md5.is_empty())
            .filter(|map| config.filters.matches_local(map))
            .map(|map| map.md5.clone())
            .collect::<Vec<_>>();
        if hashes.is_empty() {
            self.set_collection_notice(
                false,
                format!("No library maps match \"{name}\"'s filters"),
            );
            return;
        }
        match collection::add_to_collection(&path, name, &hashes) {
            Ok(()) => {
                self.set_collection_notice(
                    true,
                    format!(
                        "Added {} matching {} to \"{name}\"",
                        hashes.len(),
                        if hashes.len() == 1 { "map" } else { "maps" }
                    ),
                );
                self.load_collections();
            }
            Err(err) => {
                self.set_collection_notice(false, format!("Add to collection failed: {err:#}"))
            }
        }
    }

    /// "N of M library maps match" for the auto-add editor, cached by
    /// serialized filters + scan generation so dragging a slider doesn't
    /// re-evaluate the whole library every frame.
    fn cached_auto_match_count(&mut self) -> (usize, usize) {
        let Some(picked) = self
            .selected_collection_index
            .and_then(|index| self.collections.get(index))
            .map(|collection| collection.name.clone())
        else {
            return (0, 0);
        };
        let Some(config) = self.auto_collections.collections.get(&picked) else {
            return (0, 0);
        };
        let key = (config.filters.clone(), self.scan_generation);
        if self.auto_match_cache_key == key
            && let Some(count) = self.auto_match_cache_count
        {
            return (count, self.scan.as_ref().map_or(0, |scan| scan.maps.len()));
        }
        let Some(scan) = &self.scan else {
            return (0, 0);
        };
        let total = scan.maps.len();
        let matching = scan
            .maps
            .iter()
            .filter(|map| config.filters.matches_local(map))
            .count();
        self.auto_match_cache_key = key;
        self.auto_match_cache_count = Some(matching);
        (matching, total)
    }

    fn export_manifest(&mut self) {
        // Next to the scan cache and other app state — never the process
        // working directory, which may be read-only or surprising.
        let path = app_data_path(&self.osu_root()).join("selected_maps.tsv");
        if let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_err()
        {
            self.set_collection_notice(
                false,
                format!("Export failed: cannot create {}", parent.display()),
            );
            return;
        }
        match collection::write_manifest(&path, &self.selected_maps) {
            Ok(()) => self.set_collection_notice(
                true,
                format!("Exported the selected maps to {}", path.display()),
            ),
            Err(err) => self.set_collection_notice(false, format!("Export failed: {err:#}")),
        }
    }

    fn restore_collection_backup(&mut self) {
        let Some(path) = self.collection_db_path() else {
            self.set_collection_notice(false, "Set your Songs folder first".to_owned());
            return;
        };

        match collection::restore_collection_backup(&path) {
            Ok(()) => {
                self.set_collection_notice(
                    true,
                    format!("Restored the backup into {}", path.display()),
                );
                self.load_collections();
            }
            Err(err) => self.set_collection_notice(false, format!("Restore failed: {err:#}")),
        }
    }

    /// Path to osu!'s `collection.db`, or `None` when no Songs folder is set.
    /// There is intentionally no working-directory fallback: writing a
    /// `collection.db` next to whatever the process CWD happens to be would
    /// silently target the wrong library.
    fn collection_db_path(&self) -> Option<PathBuf> {
        let root = self.osu_root();
        if root.trim().is_empty() {
            None
        } else {
            Some(expand_prefilled_path(&root).join("collection.db"))
        }
    }

    /// osu! install root derived from the Songs folder (its parent when the
    /// folder itself is named `Songs`, otherwise the folder itself).
    fn osu_root(&self) -> String {
        derive_osu_root(&self.songs_dir)
    }

    /// Reloads per-library state when the Songs folder now points at a
    /// different install (sign-in session, repair ignores, cached scan).
    fn sync_library_state(&mut self) {
        let root = self.osu_root();
        if root == self.loaded_root {
            return;
        }
        self.loaded_root = root.clone();
        // Shrink reports and probe entries are folder-keyed: a different
        // library would render (and convert) stale paths.
        self.shrink_reports.clear();
        self.shrink_probe_cache.clear();
        self.shrink_backups.clear();
        self.shrink_log.clear();
        self.repair_ignores = load_repair_ignores(&root).unwrap_or_default();
        self.oauth_session = osu_oauth::load_oauth_session(&root);
        self.oauth_status = if self.oauth_session.is_some() {
            "Signed in with osu! (token loaded from disk)".to_owned()
        } else {
            "Not signed in with osu!".to_owned()
        };
        self.collections.clear();
        self.selected_collection_index = None;
        self.collection_missing_hashes.clear();
        self.scan = load_scan_cache(&root).ok().flatten().map(Arc::new);
        self.auto_collections =
            collection::AutoCollectionStore::load(&auto_collections_path(&root));
        self.last_scan_md5s = scan_md5_baseline(self.scan.as_deref());
        self.auto_match_cache_key = (BeatmapFilters::default(), 0);
        self.auto_match_cache_count = None;
        self.expanded_map_md5 = None;
        self.clear_background_preview();
        self.invalidate_scan_caches();
        if looks_like_lazer_root(&root) {
            self.status = LAZER_ROOT_WARNING.to_owned();
        }
    }

    fn load_collections(&mut self) {
        let Some(path) = self.collection_db_path() else {
            self.collections.clear();
            self.selected_collection_index = None;
            self.collection_missing_hashes.clear();
            self.status = "Set your Songs folder first".to_owned();
            return;
        };
        match collection::load_collection_db(&path) {
            Ok(db) => {
                let count = db.collections.len();
                self.collections = db.collections;
                self.selected_collection_index = self
                    .selected_collection_index
                    .filter(|&index| index < self.collections.len());
                self.collection_missing_hashes.clear();
                self.status = format!(
                    "Loaded {} from {}",
                    plural(count, "collection", "collections"),
                    path.display()
                );
            }
            Err(err) => {
                self.collections.clear();
                self.selected_collection_index = None;
                self.collection_missing_hashes.clear();
                self.status = format!("Collection load failed: {err:#}");
            }
        }
    }

    fn load_selected_collection_into_selection(&mut self) {
        let Some(collection) = self
            .selected_collection_index
            .and_then(|index| self.collections.get(index))
            .cloned()
        else {
            self.status = "Select a collection to load".to_owned();
            return;
        };

        self.collection_name = collection.name.clone();
        self.selected_maps.clear();
        self.selected_md5s = collection.hashes.iter().cloned().collect();
        self.collection_missing_hashes.clear();

        if let Some(scan) = &self.scan {
            let by_hash = scan
                .maps
                .iter()
                .map(|map| (map.md5.as_str(), map))
                .collect::<BTreeMap<_, _>>();
            for hash in &collection.hashes {
                if let Some(map) = by_hash.get(hash.as_str()) {
                    self.selected_maps.push((*map).clone());
                } else {
                    self.collection_missing_hashes.push(hash.clone());
                }
            }
            let missing = self.collection_missing_hashes.len();
            self.set_collection_notice(
                true,
                if missing > 0 {
                    format!(
                        "Opened \"{picked}\" — {} maps. {missing} in the collection {} not installed locally and {} kept.",
                        self.selected_maps.len(),
                        if missing == 1 { "is" } else { "are" },
                        if missing == 1 { "is" } else { "are" },
                        picked = collection.name,
                    )
                } else {
                    format!(
                        "Opened \"{picked}\" — {} maps.",
                        self.selected_maps.len(),
                        picked = collection.name
                    )
                },
            );
        } else {
            self.collection_missing_hashes = collection.hashes.clone();
            self.set_collection_notice(
                true,
                format!(
                    "Opened \"{picked}\" — load your maps in the Library tab to match its {} entries.",
                    collection.hashes.len(),
                    picked = collection.name
                ),
            );
        }
    }

    fn save_selection_to_collection(&mut self) {
        let Some(path) = self.collection_db_path() else {
            self.status = "Set your Songs folder first".to_owned();
            return;
        };
        let original_name = self
            .selected_collection_index
            .and_then(|index| self.collections.get(index))
            .map(|collection| collection.name.clone());
        let mut db = match collection::load_collection_db(&path) {
            Ok(db) => db,
            Err(err) if !path.exists() => {
                let _ = err;
                collection::CollectionDb::empty()
            }
            Err(err) => {
                self.status = format!("Collection save failed: {err:#}");
                return;
            }
        };
        let fingerprint = collection_db_fingerprint(&path);

        if let Some(original_name) = original_name.as_deref()
            && original_name != self.collection_name
        {
            collection::delete_collection(&mut db, original_name);
        }

        let mut hashes = self
            .selected_maps
            .iter()
            .map(|map| map.md5.clone())
            .collect::<Vec<_>>();
        for hash in &self.collection_missing_hashes {
            if !self.selected_md5s.contains(hash) {
                continue;
            }
            if !hashes.iter().any(|existing| existing == hash) {
                hashes.push(hash.clone());
            }
        }

        let saved_count = hashes.len();
        collection::upsert_collection_hashes(&mut db, &self.collection_name, hashes);
        match write_collection_db_checked(&path, &db, fingerprint) {
            Ok(true) => {
                self.set_collection_notice(
                    true,
                    format!(
                        "Saved collection \"{}\" — {}",
                        self.collection_name,
                        plural(saved_count, "map", "maps")
                    ),
                );
                self.load_collections();
                self.selected_collection_index = self
                    .collections
                    .iter()
                    .position(|collection| collection.name == self.collection_name);
                // This save renamed the collection (delete-and-recreate):
                // move any auto-add settings to the new name.
                if let Some(original_name) = original_name.as_deref()
                    && original_name != self.collection_name
                    && let Some(config) = self.auto_collections.collections.remove(original_name)
                {
                    self.auto_collections
                        .collections
                        .insert(self.collection_name.clone(), config);
                    self.save_auto_collections();
                }
            }
            Ok(false) => self.set_collection_notice(false, COLLECTION_DB_CHANGED_NOTE.to_owned()),
            Err(err) => {
                self.set_collection_notice(false, format!("Collection save failed: {err:#}"))
            }
        }
    }

    fn delete_selected_collection(&mut self) {
        let Some(collection_name) = self
            .selected_collection_index
            .and_then(|index| self.collections.get(index))
            .map(|collection| collection.name.clone())
        else {
            self.status = "Select a collection to delete".to_owned();
            return;
        };

        let Some(path) = self.collection_db_path() else {
            self.status = "Set your Songs folder first".to_owned();
            return;
        };
        let mut db = match collection::load_collection_db(&path) {
            Ok(db) => db,
            Err(err) => {
                self.status = format!("Collection delete failed: {err:#}");
                return;
            }
        };
        let fingerprint = collection_db_fingerprint(&path);

        if !collection::delete_collection(&mut db, &collection_name) {
            self.status = format!("Collection not found: {collection_name}");
            return;
        }

        match write_collection_db_checked(&path, &db, fingerprint) {
            Ok(true) => {
                self.set_collection_notice(
                    true,
                    format!("Deleted collection \"{collection_name}\""),
                );
                self.selected_collection_index = None;
                self.collection_missing_hashes.clear();
                if self
                    .auto_collections
                    .collections
                    .remove(&collection_name)
                    .is_some()
                {
                    self.save_auto_collections();
                }
                self.load_collections();
            }
            Ok(false) => self.set_collection_notice(false, COLLECTION_DB_CHANGED_NOTE.to_owned()),
            Err(err) => {
                self.set_collection_notice(false, format!("Collection delete failed: {err:#}"))
            }
        }
    }

    fn delete_selected_non_std_modes(&mut self) {
        let selection = DeleteModeSelection {
            taiko: self.delete_taiko,
            catch: self.delete_catch,
            mania: self.delete_mania,
        };
        if !selection.any() {
            self.status = "Select at least one non-std mode to delete".to_owned();
            return;
        }

        let Some(scan) = &mut self.scan else {
            self.status = "Scan your Songs directory before deleting non-std maps".to_owned();
            return;
        };
        let scan = Arc::make_mut(scan);

        let targets = scan
            .maps
            .iter()
            .filter(|map| selection.matches(map.mode))
            .map(|map| map.path.clone())
            .collect::<BTreeSet<_>>();
        if targets.is_empty() {
            self.status = "No scanned maps match the selected non-std modes".to_owned();
            return;
        }

        let mut deleted = BTreeSet::new();
        let mut failures = Vec::new();
        for path in &targets {
            match fs::remove_file(path) {
                Ok(()) => {
                    deleted.insert(path.clone());
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    deleted.insert(path.clone());
                }
                Err(err) => failures.push(format!("{}: {err}", path.display())),
            }
        }

        let mut removed_folders = 0_usize;
        if !deleted.is_empty() {
            scan.maps.retain(|map| !deleted.contains(&map.path));
            scan.file_meta.retain(|path, _| !deleted.contains(path));
            scan.problems
                .retain(|issue| !deleted.contains(&issue.beatmap));
            scan.sets = build_sets_for_scan(&scan.maps);
            let mode = self.filters.mode;
            self.retain_selected_maps(|map| !deleted.contains(&map.path) && mode.matches(map.mode));
            self.invalidate_scan_caches();
            removed_folders = remove_empty_folders(
                deleted
                    .iter()
                    .filter_map(|path| path.parent().map(Path::to_path_buf)),
            );
        }

        self.status = if failures.is_empty() {
            format!(
                "Deleted {} non-std {}{}",
                deleted.len(),
                if deleted.len() == 1 {
                    "difficulty file"
                } else {
                    "difficulty files"
                },
                if removed_folders > 0 {
                    format!(
                        ", removed {removed_folders} empty {}",
                        if removed_folders == 1 {
                            "folder"
                        } else {
                            "folders"
                        }
                    )
                } else {
                    String::new()
                }
            )
        } else {
            format!(
                "Deleted {} non-std difficulty files; {} failed: {}",
                deleted.len(),
                failures.len(),
                failures.join("; ")
            )
        };
    }

    fn start_repair_all(&mut self) {
        if self.is_repairing {
            self.status = "A repair job is already running".to_owned();
            return;
        }

        if self.scan.is_none() {
            self.status = "Scan your Songs directory before repairing maps".to_owned();
            return;
        }

        self.refresh_repair_jobs_now();
        let jobs = self.repair_jobs_cache.clone();
        if jobs.is_empty() {
            self.status = "No repairable corrupted beatmapsets found".to_owned();
            return;
        }

        self.spawn_repair_jobs(jobs);
    }

    fn start_repair_single(&mut self, beatmapset_id: i64) {
        if self.is_repairing {
            self.status = "A repair job is already running".to_owned();
            return;
        }

        self.refresh_repair_jobs_now();
        let Some(job) = self
            .repair_jobs_cache
            .iter()
            .find(|job| job.beatmapset_id == beatmapset_id)
            .cloned()
        else {
            self.status = format!("No repair job found for set {beatmapset_id}");
            return;
        };

        self.spawn_repair_jobs(vec![job]);
    }

    fn spawn_repair_jobs(&mut self, jobs: Vec<RepairJob>) {
        let (tx, rx) = mpsc::channel();
        self.status = format!(
            "Starting repair for {}",
            plural(jobs.len(), "beatmapset", "beatmapsets")
        );
        let backend_url = osu_oauth::backend_url();
        let osu_root = self.osu_root();
        let oauth_session = self.oauth_session.clone();
        std::thread::spawn(move || {
            run_repair_jobs(jobs, backend_url, osu_root, oauth_session, tx);
        });
        self.repair_rx = Some(rx);
    }

    fn shrink_backup_dir(&self) -> PathBuf {
        app_data_path(&self.osu_root()).join("shrink-backups")
    }

    /// Analyze every scanned set folder for shrinkable assets. Results
    /// stream in per set; sets with work are selected by default.
    fn start_shrink_analysis(&mut self) {
        if self.is_analyzing || self.is_shrinking {
            self.status = "Shrink analysis or run already in progress".to_owned();
            return;
        }
        let Some(scan) = &self.scan else {
            self.status = "Scan your Songs directory before shrinking".to_owned();
            return;
        };
        if scan.sets.is_empty() {
            self.status = "No beatmapsets scanned yet".to_owned();
            return;
        }
        let bins = shrink::resolve_bins(ffmpeg_executable());
        if bins.ffprobe.is_none() {
            self.status =
                "ffprobe not found next to ffmpeg — audio/video plans will skip; images still work"
                    .to_owned();
        }
        let targets: Vec<(PathBuf, String, Vec<LocalBeatmap>)> = scan
            .sets
            .iter()
            .map(|set| {
                let label = set
                    .folder
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("set")
                    .to_owned();
                (set.folder.clone(), label, set.maps.clone())
            })
            .collect();
        let options = self.shrink_options.clone();
        let probe_cache = std::mem::take(&mut self.shrink_probe_cache);
        let (tx, rx) = mpsc::channel();
        self.analysis_rx = Some(rx);
        self.is_analyzing = true;
        self.analysis_done = 0;
        self.analysis_total = targets.len();
        // Library analysis replaces set reports but keeps appended skin
        // reports (different root, different lifecycle).
        if let Some(skins_dir) = skins_dir_for(&self.osu_root()) {
            self.shrink_reports
                .retain(|r| r.folder.starts_with(&skins_dir));
        } else {
            self.shrink_reports.clear();
        }
        self.status = format!(
            "Checking {}…",
            plural(targets.len(), "set folder", "set folders")
        );
        // Already-shrunk files are skipped via the on-disk shrink cache,
        // loaded once here and shared read-only by every worker.
        let shrink_cache = shrink::ShrinkCache::load(&shrink_cache_path(&self.osu_root()));
        if shrink_cache.len() > 0 {
            self.status = format!(
                "Checking set folders ({} remembered as already shrunk)…",
                shrink_cache.len()
            );
        }
        let shrink_cache = Arc::new(shrink_cache);
        let analysis_cancel = Arc::new(AtomicBool::new(false));
        self.analysis_cancel = Some(analysis_cancel.clone());
        let analysis_pause = Arc::new(AtomicBool::new(false));
        self.analysis_pause = Some(analysis_pause.clone());
        std::thread::spawn(move || {
            let _ = tx.send(ShrinkAnalysisEvent::Started {
                sets: targets.len(),
            });
            // Worker pool over set folders: ffprobe is process-spawn
            // bound, so several in flight hide the latency almost
            // linearly. Each worker owns a private cache shard; they
            // merge at the end (no lock contention on the hot path).
            let workers = std::thread::available_parallelism()
                .map(|n| n.get().min(8))
                .unwrap_or(4)
                .min(targets.len().max(1));
            let next = Arc::new(AtomicUsize::new(0));
            let targets = Arc::new(targets);
            std::thread::scope(|scope| {
                let mut shards = Vec::with_capacity(workers);
                for _ in 0..workers {
                    let tx = tx.clone();
                    let targets = targets.clone();
                    let next = next.clone();
                    let bins = bins.clone();
                    let options = options.clone();
                    let shrink_cache = shrink_cache.clone();
                    let cancel = analysis_cancel.clone();
                    let pause = analysis_pause.clone();
                    shards.push(scope.spawn(move || {
                        let mut local = shrink::ProbeCache::new();
                        loop {
                            if cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            if !shrink::wait_while_paused(&pause, &cancel) {
                                break;
                            }
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            let Some((folder, label, maps)) = targets.get(index) else {
                                break;
                            };
                            let report = shrink::analyze_set(
                                folder,
                                label.clone(),
                                maps,
                                &bins,
                                &options,
                                &mut local,
                                &shrink_cache,
                            );
                            if tx.send(ShrinkAnalysisEvent::Report { report }).is_err() {
                                break;
                            }
                        }
                        local
                    }));
                }
                let mut merged = probe_cache;
                for shard in shards {
                    if let Ok(local) = shard.join() {
                        merged.extend(local);
                    }
                }
                let _ = tx.send(ShrinkAnalysisEvent::Finished { cache: merged });
            });
        });
    }

    /// Append skin reports without touching set reports. Skins live
    /// under `<osu root>/Skins`; each subfolder is one skin.
    fn start_skin_analysis(&mut self) {
        if self.is_analyzing || self.is_shrinking {
            self.status = "Shrink analysis or run already in progress".to_owned();
            return;
        }
        let Some(skins_dir) = skins_dir_for(&self.osu_root()) else {
            self.status = "Set your Songs folder first so the Skins folder can be found".to_owned();
            return;
        };
        if !skins_dir.is_dir() {
            self.status = format!("No Skins folder next to Songs ({})", skins_dir.display());
            return;
        }
        let mut targets: Vec<(PathBuf, String)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&skins_dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let label = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("skin")
                    .to_owned();
                targets.push((path, format!("🎨 {label}")));
            }
        }
        targets.sort();
        if targets.is_empty() {
            self.status = "No skins found".to_owned();
            return;
        }
        // Skip skins already analyzed this session.
        targets.retain(|(folder, _)| !self.shrink_reports.iter().any(|r| &r.folder == folder));
        if targets.is_empty() {
            self.status = "All skins already analyzed".to_owned();
            return;
        }
        let probe_cache = std::mem::take(&mut self.shrink_probe_cache);
        let options = self.shrink_options.clone();
        let shrink_cache = Arc::new(shrink::ShrinkCache::load(&shrink_cache_path(
            &self.osu_root(),
        )));
        let analysis_cancel = Arc::new(AtomicBool::new(false));
        self.analysis_cancel = Some(analysis_cancel.clone());
        let analysis_pause = Arc::new(AtomicBool::new(false));
        self.analysis_pause = Some(analysis_pause.clone());
        let (tx, rx) = mpsc::channel();
        self.analysis_rx = Some(rx);
        self.is_analyzing = true;
        self.analysis_done = 0;
        self.analysis_total = targets.len();
        self.status = format!("Checking {}…", plural(targets.len(), "skin", "skins"));
        std::thread::spawn(move || {
            let _ = tx.send(ShrinkAnalysisEvent::Started {
                sets: targets.len(),
            });
            for (folder, label) in targets {
                if analysis_cancel.load(Ordering::Relaxed) {
                    break;
                }
                if !shrink::wait_while_paused(&analysis_pause, &analysis_cancel) {
                    break;
                }
                // Skins never probe (image headers only), so the probe
                // cache passes through untouched.
                let report = shrink::analyze_skin(&folder, label, &options, &shrink_cache);
                if tx.send(ShrinkAnalysisEvent::Report { report }).is_err() {
                    break;
                }
            }
            let _ = tx.send(ShrinkAnalysisEvent::Finished { cache: probe_cache });
        });
    }

    fn start_shrink_run(&mut self) {
        if self.is_shrinking || self.is_analyzing {
            self.status = "A shrink run or analysis is already in progress".to_owned();
            return;
        }
        let selected: Vec<SetShrinkReport> = self
            .shrink_reports
            .iter()
            .filter(|r| r.work_items() > 0)
            .cloned()
            .collect();
        if selected.is_empty() {
            self.status = "Nothing to shrink — analyze first".to_owned();
            return;
        }
        if self.scan.is_none() {
            self.status = "Scan your Songs directory before shrinking".to_owned();
            return;
        }
        let mut jobs = Vec::new();
        for report in selected {
            jobs.push(ShrinkJob { report });
        }
        let bins = shrink::resolve_bins(ffmpeg_executable());
        let backup_dir = self.shrink_backup_dir();
        let cache_file = shrink_cache_path(&self.osu_root());
        let options = self.shrink_options.clone();
        let delete_orphans = options.delete_orphans;
        let cancel = Arc::new(AtomicBool::new(false));
        self.shrink_cancel = Some(cancel.clone());
        let pause = Arc::new(AtomicBool::new(false));
        self.shrink_pause = Some(pause.clone());
        let (tx, rx) = mpsc::channel();
        self.shrink_rx = Some(rx);
        self.is_shrinking = true;
        self.status = format!("Starting shrink for {}", plural(jobs.len(), "set", "sets"));
        std::thread::spawn(move || {
            shrink::run_shrink_jobs(
                jobs,
                bins,
                options,
                backup_dir,
                delete_orphans,
                cancel,
                pause,
                tx,
                cache_file,
            );
        });
    }

    fn stop_shrink(&mut self) {
        if let Some(cancel) = self.shrink_cancel.as_ref() {
            cancel.store(true, Ordering::Relaxed);
            self.status = "Stopping shrink after the current file…".to_owned();
        }
    }

    fn stop_shrink_analysis(&mut self) {
        if let Some(cancel) = self.analysis_cancel.as_ref() {
            cancel.store(true, Ordering::Relaxed);
            self.status = "Stopping analysis after the current folder…".to_owned();
        }
    }

    fn toggle_analysis_pause(&mut self) {
        if let Some(pause) = self.analysis_pause.as_ref() {
            let paused = !pause.load(Ordering::Relaxed);
            pause.store(paused, Ordering::Relaxed);
            self.status = if paused {
                "Analysis paused — resume to continue".to_owned()
            } else {
                "Analysis resumed".to_owned()
            };
        }
    }

    fn toggle_shrink_pause(&mut self) {
        if let Some(pause) = self.shrink_pause.as_ref() {
            let paused = !pause.load(Ordering::Relaxed);
            pause.store(paused, Ordering::Relaxed);
            self.status = if paused {
                "Shrink paused after the current file — resume to continue".to_owned()
            } else {
                "Shrink resumed".to_owned()
            };
        }
    }

    fn toggle_update_pause(&mut self) {
        if let Some(pause) = self.update_pause.as_ref() {
            let paused = !pause.load(Ordering::Relaxed);
            pause.store(paused, Ordering::Relaxed);
            self.status = if paused {
                "Update paused after the current set — resume to continue".to_owned()
            } else {
                "Update resumed".to_owned()
            };
        }
    }

    fn update_paused(&self) -> bool {
        self.update_pause
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn stop_update(&mut self) {
        if let Some(cancel) = self.update_cancel.as_ref() {
            cancel.store(true, Ordering::Relaxed);
            self.status = "Stopping update after the current set…".to_owned();
        }
    }

    fn toggle_update_check_pause(&mut self) {
        if let Some(pause) = self.update_check_pause.as_ref() {
            let paused = !pause.load(Ordering::Relaxed);
            pause.store(paused, Ordering::Relaxed);
            self.status = if paused {
                "Update check paused — resume to continue".to_owned()
            } else {
                "Update check resumed".to_owned()
            };
        }
    }

    fn update_check_paused(&self) -> bool {
        self.update_check_pause
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn stop_update_check(&mut self) {
        if let Some(cancel) = self.update_check_cancel.as_ref() {
            cancel.store(true, Ordering::Relaxed);
            self.status = "Stopping update check after the current request…".to_owned();
        }
    }

    fn analysis_paused(&self) -> bool {
        self.analysis_pause
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn shrink_paused(&self) -> bool {
        self.shrink_pause
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn upsert_shrink_log(&mut self, label: String, status: RepairLogStatus, message: String) {
        if let Some(entry) = self.shrink_log.iter_mut().find(|e| e.label == label) {
            entry.status = status;
            entry.message = message;
        } else {
            self.shrink_log.push(JobLogEntry {
                label,
                status,
                message,
            });
        }
    }

    fn upsert_extras_log(&mut self, label: String, status: RepairLogStatus, message: String) {
        if let Some(entry) = self.extras_log.iter_mut().find(|e| e.label == label) {
            entry.status = status;
            entry.message = message;
        } else {
            self.extras_log.push(JobLogEntry {
                label,
                status,
                message,
            });
        }
    }

    // ── Extras: bulk background replacement ──

    fn pick_extras_image(&mut self) {
        if self.extras_running || self.extras_rolling_back || self.extras_image_rx.is_some() {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Images", extras::SUPPORTED_EXTS)
            .pick_file()
        {
            self.import_extras_image(path);
        }
    }

    fn clear_extras_image(&mut self) {
        self.extras_image_bytes = None;
        self.extras_image_ext = None;
        self.extras_image_name = None;
        self.extras_image_texture = None;
        self.extras_image_size = None;
    }

    /// One folder per distinct beatmapset folder in the scan, sorted so the
    /// run order is stable and the progress bar moves predictably.
    fn extras_target_folders(&self) -> Vec<PathBuf> {
        self.scan
            .as_ref()
            .map(|scan| {
                scan.maps
                    .iter()
                    .map(|map| map.folder.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn start_extras_apply(&mut self) {
        if self.extras_running || self.extras_rolling_back {
            self.status = "A background job is already running".to_owned();
            return;
        }
        if self.is_scanning {
            self.status = "Wait for the scan to finish before applying".to_owned();
            return;
        }
        let Some(image) = self.extras_image_bytes.clone() else {
            self.status = "Import an image first".to_owned();
            return;
        };
        let Some(ext) = self.extras_image_ext.clone() else {
            self.status = "Import an image first".to_owned();
            return;
        };
        let folders = self.extras_target_folders();
        if folders.is_empty() {
            self.status = "No beatmapsets to update — scan your library first".to_owned();
            return;
        }
        // One rollback manifest per apply, named by timestamp so the newest
        // job is the lexicographic winner when looking for it later.
        let backups = extras_backup_dir(&self.osu_root());
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let mut job_id = stamp.clone();
        let mut manifest_path = backups.join(format!("{job_id}.json"));
        let mut suffix = 2;
        while manifest_path.exists() {
            job_id = format!("{stamp}-{suffix}");
            manifest_path = backups.join(format!("{job_id}.json"));
            suffix += 1;
        }
        let image_name = self.extras_image_name.clone().unwrap_or_default();
        let cache_file = extras_cache_path(&self.osu_root());
        let cancel = Arc::new(AtomicBool::new(false));
        self.extras_cancel = Some(cancel.clone());
        let (tx, rx) = mpsc::channel();
        self.extras_rx = Some(rx);
        self.extras_running = true;
        self.status = format!(
            "Starting background replacement for {}",
            plural(folders.len(), "set folder", "set folders")
        );
        std::thread::spawn(move || {
            extras::run_background_jobs(
                folders,
                image,
                ext,
                image_name,
                cancel,
                tx,
                backups.join(&job_id),
                manifest_path,
                cache_file,
            );
        });
    }

    fn stop_extras(&mut self) {
        if let Some(cancel) = self.extras_cancel.as_ref() {
            cancel.store(true, Ordering::Relaxed);
            self.status = "Stopping after the current folder…".to_owned();
        }
    }

    fn start_extras_rollback(&mut self) {
        if self.extras_running || self.extras_rolling_back {
            self.status = "A background job is already running".to_owned();
            return;
        }
        if self.is_scanning {
            self.status = "Wait for the scan to finish before rolling back".to_owned();
            return;
        }
        let Some(job) = self.extras_last_job.clone() else {
            self.status = "No background change to undo".to_owned();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.rollback_cancel = Some(cancel.clone());
        let (tx, rx) = mpsc::channel();
        self.rollback_rx = Some(rx);
        self.extras_rolling_back = true;
        self.status = format!("Undoing the background change from {}…", job.when);
        std::thread::spawn(move || {
            extras::run_rollback_job(job.manifest_path, cancel, tx);
        });
    }

    fn stop_extras_rollback(&mut self) {
        if let Some(cancel) = self.rollback_cancel.as_ref() {
            cancel.store(true, Ordering::Relaxed);
            self.status = "Stopping rollback after the current folder…".to_owned();
        }
    }

    fn poll_extras(&mut self, ctx: &egui::Context) {
        // Imported-image decode result: exactly one message per pick.
        if let Some(rx) = self.extras_image_rx.take() {
            match rx.try_recv() {
                Ok(Ok(image)) => {
                    let texture = ctx.load_texture(
                        "extras-background",
                        image.preview.clone(),
                        egui::TextureOptions::LINEAR,
                    );
                    self.extras_image_texture = Some(texture);
                    self.extras_image_bytes = Some(image.bytes);
                    self.extras_image_ext = Some(image.ext);
                    self.extras_image_size = Some(image.size);
                    let (width, height) = image.size;
                    self.status = format!(
                        "Imported {} ({}×{}, {} bytes) — ready to apply",
                        self.extras_image_name.as_deref().unwrap_or("image"),
                        width,
                        height,
                        self.extras_image_bytes
                            .as_ref()
                            .map_or(0, |bytes| bytes.len())
                    );
                }
                Ok(Err(err)) => {
                    self.clear_extras_image();
                    self.status = format!("Image import failed: {err:#}");
                }
                Err(mpsc::TryRecvError::Empty) => self.extras_image_rx = Some(rx),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }

        // Background-replacement job events.
        if let Some(rx) = self.extras_rx.take() {
            let mut keep_rx = true;
            let mut disconnected = false;
            loop {
                let event = match rx.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                };
                match event {
                    ExtrasEvent::Started { folders } => {
                        self.extras_folders_total = folders;
                        self.extras_folders_done = 0;
                        self.extras_files_replaced = 0;
                        self.extras_files_cached = 0;
                        self.extras_files_skipped = 0;
                        self.extras_successes = 0;
                        self.extras_failures = 0;
                        self.extras_log.clear();
                        self.extras_touched_folders.clear();
                        self.extras_progress = format!(
                            "Applying background to {}…",
                            plural(folders, "set folder", "set folders")
                        );
                        self.status = self.extras_progress.clone();
                    }
                    ExtrasEvent::FolderDone {
                        folder,
                        files,
                        cached,
                        skipped,
                    } => {
                        self.extras_folders_done += 1;
                        self.extras_successes += 1;
                        self.extras_files_replaced += files;
                        self.extras_files_cached += cached;
                        self.extras_files_skipped += skipped;
                        self.extras_touched_folders.insert(folder.clone());
                        let label = folder
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("set")
                            .to_owned();
                        let mut message = format!(
                            "{} replaced",
                            plural(files, "background file", "background files")
                        );
                        if cached > 0 {
                            message.push_str(&format!(" · {cached} already up to date"));
                        }
                        if skipped > 0 {
                            message.push_str(&format!(" · {skipped} skipped (format)"));
                        }
                        self.upsert_extras_log(label, RepairLogStatus::Success, message);
                        self.extras_progress = format!(
                            "Applying background… {}/{}",
                            self.extras_folders_done,
                            plural(self.extras_folders_total, "folder", "folders")
                        );
                    }
                    ExtrasEvent::FolderFailed { folder, message } => {
                        self.extras_folders_done += 1;
                        self.extras_failures += 1;
                        self.extras_touched_folders.insert(folder.clone());
                        let label = folder
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("set")
                            .to_owned();
                        self.upsert_extras_log(label, RepairLogStatus::Failed, message.clone());
                        self.extras_progress = format!(
                            "Applying background… {}/{} — last failed: {message}",
                            self.extras_folders_done,
                            plural(self.extras_folders_total, "folder", "folders")
                        );
                    }
                    ExtrasEvent::Failed { message } => {
                        self.extras_progress = format!("Failed: {message}");
                        self.status = self.extras_progress.clone();
                    }
                    ExtrasEvent::Finished { files, elapsed_s } => {
                        self.extras_running = false;
                        let cancelled = self
                            .extras_cancel
                            .as_ref()
                            .is_some_and(|flag| flag.load(Ordering::Relaxed));
                        let skipped_note = if self.extras_files_skipped > 0 {
                            format!(
                                ", {} skipped (unsupported format)",
                                plural(self.extras_files_skipped, "file", "files")
                            )
                        } else {
                            String::new()
                        };
                        let cached_note = if self.extras_files_cached > 0 {
                            format!(", {} already up to date (cached)", self.extras_files_cached)
                        } else {
                            String::new()
                        };
                        self.status = format!(
                            "Backgrounds {} in {:.0}s: {} ok, {} failed, {} replaced{}{} — rescanning",
                            if cancelled { "cancelled" } else { "replaced" },
                            elapsed_s,
                            plural(self.extras_successes, "folder", "folders"),
                            plural(self.extras_failures, "folder", "folders"),
                            plural(files, "image file", "image files"),
                            cached_note,
                            skipped_note,
                        );
                        let touched = std::mem::take(&mut self.extras_touched_folders);
                        if !touched.is_empty() {
                            self.prune_scan_folders(&touched);
                        }
                        keep_rx = false;
                        if !touched.is_empty() && !self.is_scanning {
                            self.start_scan();
                        }
                        self.refresh_last_extras_job();
                    }
                }
            }
            if keep_rx {
                if disconnected {
                    self.extras_running = false;
                    self.status = "Background replacement worker disconnected".to_owned();
                } else {
                    self.extras_rx = Some(rx);
                }
            }
        }
    }

    fn poll_extras_rollback(&mut self) {
        let Some(rx) = self.rollback_rx.take() else {
            return;
        };
        let mut keep_rx = true;
        let mut disconnected = false;
        loop {
            let event = match rx.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            };
            match event {
                RollbackEvent::Started { folders } => {
                    self.rollback_folders_total = folders;
                    self.rollback_folders_done = 0;
                    self.rollback_restored = 0;
                    self.rollback_successes = 0;
                    self.rollback_failures = 0;
                    self.extras_log.clear();
                    self.rollback_touched_folders.clear();
                    self.rollback_progress = format!(
                        "Undoing backgrounds… {}",
                        plural(folders, "set folder", "set folders")
                    );
                    self.status = self.rollback_progress.clone();
                }
                RollbackEvent::FolderDone { folder, restored } => {
                    self.rollback_folders_done += 1;
                    self.rollback_successes += 1;
                    self.rollback_restored += restored;
                    self.rollback_touched_folders.insert(folder.clone());
                    let label = folder
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("set")
                        .to_owned();
                    self.upsert_extras_log(
                        label,
                        RepairLogStatus::Success,
                        format!(
                            "{} restored",
                            plural(restored, "background file", "background files")
                        ),
                    );
                    self.rollback_progress = format!(
                        "Undoing backgrounds… {}/{}",
                        self.rollback_folders_done,
                        plural(self.rollback_folders_total, "folder", "folders")
                    );
                }
                RollbackEvent::FolderFailed { folder, message } => {
                    self.rollback_folders_done += 1;
                    self.rollback_failures += 1;
                    self.rollback_touched_folders.insert(folder.clone());
                    let label = folder
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("set")
                        .to_owned();
                    self.upsert_extras_log(label, RepairLogStatus::Failed, message.clone());
                    self.rollback_progress = format!(
                        "Undoing backgrounds… {}/{} — last failed: {message}",
                        self.rollback_folders_done,
                        plural(self.rollback_folders_total, "folder", "folders")
                    );
                }
                RollbackEvent::Failed { message } => {
                    self.rollback_progress = format!("Failed: {message}");
                    self.status = self.rollback_progress.clone();
                }
                RollbackEvent::Finished {
                    restored,
                    cleaned,
                    elapsed_s,
                } => {
                    self.extras_rolling_back = false;
                    let cancelled = self
                        .rollback_cancel
                        .as_ref()
                        .is_some_and(|flag| flag.load(Ordering::Relaxed));
                    let kept_note = if cleaned {
                        String::new()
                    } else {
                        " — undo data kept".to_owned()
                    };
                    self.status = format!(
                        "Undo {} in {:.0}s: {} ok, {} failed, {} restored{} — rescanning",
                        if cancelled { "cancelled" } else { "finished" },
                        elapsed_s,
                        plural(self.rollback_successes, "folder", "folders"),
                        plural(self.rollback_failures, "folder", "folders"),
                        plural(restored, "background file", "background files"),
                        kept_note,
                    );
                    let touched = std::mem::take(&mut self.rollback_touched_folders);
                    if !touched.is_empty() {
                        self.prune_scan_folders(&touched);
                    }
                    keep_rx = false;
                    if !touched.is_empty() && !self.is_scanning {
                        self.start_scan();
                    }
                    self.refresh_last_extras_job();
                }
            }
        }
        if keep_rx {
            if disconnected {
                self.extras_rolling_back = false;
                self.status = "Rollback worker disconnected".to_owned();
            } else {
                self.rollback_rx = Some(rx);
            }
        }
    }

    fn refresh_last_extras_job(&mut self) {
        self.extras_last_job = read_last_extras_job(&self.osu_root());
        self.extras_last_job_loaded = true;
    }

    /// Restore one session backup over its set folder, then rescan it.
    fn restore_shrink_backup(&mut self, index: usize) {
        if self.is_shrinking || self.is_analyzing {
            self.status = "Wait for the shrink run to finish before restoring".to_owned();
            return;
        }
        let Some(record) = self.shrink_backups.get(index).cloned() else {
            return;
        };
        match shrink::restore_backup(&record.zip, &record.folder) {
            Ok(count) => {
                self.status = format!(
                    "Restored {} to {}",
                    plural(count, "file", "files"),
                    record.folder.display()
                );
                let folder = record.folder.clone();
                let mut touched = BTreeSet::new();
                touched.insert(folder.clone());
                self.prune_scan_folders(&touched);
                if !self.is_scanning {
                    self.start_scan();
                }
                // Analysis is now stale for the restored folder.
                self.shrink_reports.retain(|r| r.folder != folder);
            }
            Err(err) => {
                self.status = format!("Restore failed: {err:#}");
            }
        }
    }

    fn start_update_check(&mut self) {
        if self.is_checking_updates || self.is_updating {
            self.status = "An update check or update is already running".to_owned();
            return;
        }

        let Some(scan) = &self.scan else {
            self.status = "Scan your Songs directory before checking for updates".to_owned();
            return;
        };

        let (targets, uncheckable) = updates::build_check_targets(&scan.maps);
        if targets.is_empty() {
            self.status = "No beatmapsets with online ids found to check".to_owned();
            return;
        }

        let (tx, rx) = mpsc::channel();
        self.update_check_rx = Some(rx);
        let pause = Arc::new(AtomicBool::new(false));
        self.update_check_pause = Some(pause.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.update_check_cancel = Some(cancel.clone());
        self.update_check_db_note = None;
        self.update_log.clear();
        self.status = format!(
            "Starting update check for {}",
            plural(targets.len(), "beatmapset", "beatmapsets")
        );
        let backend_url = osu_oauth::backend_url();
        let osu_root = self.osu_root();
        let oauth_session = self.oauth_session.clone();
        std::thread::spawn(move || {
            run_update_check(
                targets,
                uncheckable,
                backend_url,
                osu_root,
                oauth_session,
                tx,
                pause,
                cancel,
            );
        });
    }

    fn update_job_for_set(&self, beatmapset_id: i64) -> Option<updates::UpdateJob> {
        self.outdated_sets
            .iter()
            .find(|set| set.beatmapset_id == beatmapset_id)
            .map(|set| updates::UpdateJob {
                beatmapset_id,
                folders: set.folders.clone(),
            })
    }

    fn start_update_all(&mut self) {
        if self.is_updating || self.is_checking_updates {
            self.status = "An update check or update is already running".to_owned();
            return;
        }
        if self.outdated_sets.is_empty() {
            self.status = "Check for updates first".to_owned();
            return;
        }
        let jobs = self
            .outdated_sets
            .iter()
            .filter_map(|set| self.update_job_for_set(set.beatmapset_id))
            .collect::<Vec<_>>();
        self.spawn_update_jobs(jobs);
    }

    fn start_update_single(&mut self, beatmapset_id: i64) {
        if self.is_updating || self.is_checking_updates {
            self.status = "An update check or update is already running".to_owned();
            return;
        }
        let Some(job) = self.update_job_for_set(beatmapset_id) else {
            self.status = format!("No pending update found for set {beatmapset_id}");
            return;
        };
        self.spawn_update_jobs(vec![job]);
    }

    fn spawn_update_jobs(&mut self, jobs: Vec<updates::UpdateJob>) {
        if jobs.is_empty() {
            self.status = "Nothing to update".to_owned();
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        let pause = Arc::new(AtomicBool::new(false));
        self.update_pause = Some(pause.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.update_cancel = Some(cancel.clone());
        self.status = format!(
            "Starting update for {}",
            plural(jobs.len(), "beatmapset", "beatmapsets")
        );
        let backend_url = osu_oauth::backend_url();
        let osu_root = self.osu_root();
        let oauth_session = self.oauth_session.clone();
        std::thread::spawn(move || {
            run_update_jobs(
                jobs,
                backend_url,
                osu_root,
                oauth_session,
                tx,
                pause,
                cancel,
            );
        });
    }

    /// Manual app update: ask GitHub for the latest release (user-triggered).
    fn start_app_update_check(&mut self) {
        if self.app_update_checking || self.app_update_downloading || self.app_update_installing {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.app_update_rx = Some(rx);
        self.app_update_checking = true;
        self.app_update_status = "Checking for app updates…".to_owned();
        self.app_update_error = None;
        self.app_update_up_to_date = false;
        spawn_app_update_check_worker(tx);
    }

    /// One-shot passive check at startup: when a newer release exists, the
    /// update button gets highlighted. Fails silently — this is a highlight,
    /// not a notification, so network errors must not disturb the user.
    fn start_app_update_background_check(&mut self) {
        if self.app_update_checking || self.app_update_downloading || self.app_update_installing {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.app_update_rx = Some(rx);
        self.app_update_checking = true;
        self.app_update_background_check = true;
        spawn_app_update_check_worker(tx);
    }

    /// Manual app update: download the release, swap the exe, restart.
    fn start_app_update_download(&mut self) {
        let Some(release) = self.app_update_release.clone() else {
            return;
        };
        if self.app_update_downloading || self.app_update_installing {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.app_update_rx = Some(rx);
        self.app_update_downloading = true;
        self.app_update_downloaded = 0;
        self.app_update_total = None;
        self.app_update_status = format!("Downloading {}…", release.asset_name);
        self.app_update_error = None;
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let download = app_update::download_release_asset(&release, &|done, total| {
                let _ = progress_tx.send(AppUpdateEvent::DownloadProgress { done, total });
            });
            let staged = match download {
                Ok(staged) => staged,
                Err(err) => {
                    let _ = tx.send(AppUpdateEvent::Failed {
                        message: format!("{err:#}"),
                    });
                    return;
                }
            };
            let fresh = match app_update::extract_fresh_exe(&staged, &release.asset_name) {
                Ok(fresh) => fresh,
                Err(err) => {
                    let _ = tx.send(AppUpdateEvent::Failed {
                        message: format!("{err:#}"),
                    });
                    return;
                }
            };
            // The staged zip is no longer needed once the exe is extracted.
            if staged != fresh {
                let _ = fs::remove_file(&staged);
            }
            let _ = tx.send(AppUpdateEvent::DownloadFinished);
            if let Err(err) = app_update::install_and_restart(&fresh) {
                let _ = tx.send(AppUpdateEvent::Failed {
                    message: format!("{err:#}"),
                });
            }
            // On success `install_and_restart` exits the process, so no
            // further event is needed.
        });
    }

    /// Drains scan-cache save failures from the off-thread writer. The
    /// write runs after `ScanEvent::Finished`, so its errors cannot update
    /// the status inline anymore.
    fn poll_cache_save(&mut self) {
        let Some(rx) = self.cache_save_rx.as_ref() else {
            return;
        };
        let mut failure = None;
        while let Ok(message) = rx.try_recv() {
            failure = Some(message);
        }
        if let Some(message) = failure {
            self.status = format!("{}; cache save failed: {message}", self.status);
        }
    }

    /// Lands the library loaded off-thread at startup. The app stays
    /// usable meanwhile; the per-generation caches rebuild themselves when
    /// the scan appears. Results for a different root (picked while the
    /// load was running) are discarded.
    fn poll_scan_cache_load(&mut self) {
        let Some(rx) = self.scan_cache_rx.as_ref() else {
            return;
        };
        let mut loaded = None;
        while let Ok((root, scan)) = rx.try_recv() {
            loaded = Some((root, scan));
        }
        let Some((root, scan)) = loaded else {
            return;
        };
        self.scan_cache_rx = None;
        // The user pointed at another install while the load ran: the
        // result is for a library that is no longer selected.
        if self.osu_root() != root {
            return;
        }
        let Some(scan) = scan else {
            return;
        };
        let matching_maps = scan
            .maps
            .iter()
            .filter(|map| matches_visible_filters(&self.filters, map))
            .count();
        let repair_issues = visible_problems(
            &scan.problems,
            self.repair_ignores.ignore_missing_backgrounds,
        )
        .count();
        if self.status == LOADING_LIBRARY_STATUS {
            self.status = format!(
                "Loaded cached scan: {matching_maps} matching maps from {} scanned maps, {} sets, {}",
                scan.maps.len(),
                scan.sets.len(),
                plural(repair_issues, "repair issue", "repair issues")
            );
        }
        self.last_scan_md5s = scan_md5_baseline(Some(&scan));
        self.scan = Some(scan);
    }

    fn poll_app_update(&mut self) {
        let Some(rx) = self.app_update_rx.take() else {
            return;
        };
        let mut keep_rx = true;
        loop {
            let event = match rx.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.app_update_checking
                        || self.app_update_downloading
                        || self.app_update_installing
                    {
                        self.app_update_checking = false;
                        self.app_update_downloading = false;
                        self.app_update_installing = false;
                        self.app_update_error = Some("Update worker stopped".to_owned());
                        self.app_update_status = "App update failed".to_owned();
                    }
                    keep_rx = false;
                    break;
                }
            };
            match event {
                AppUpdateEvent::CheckResult(Ok(None)) => {
                    self.app_update_checking = false;
                    self.app_update_release = None;
                    self.app_update_up_to_date = true;
                    self.app_update_status = format!(
                        "{} is the latest version",
                        app_update::current_version_text()
                    );
                    if !self.app_update_background_check {
                        self.status = self.app_update_status.clone();
                    }
                }
                AppUpdateEvent::CheckResult(Ok(Some(release))) => {
                    self.app_update_checking = false;
                    self.app_update_release = Some(release.clone());
                    self.app_update_up_to_date = false;
                    self.app_update_status = format!(
                        "Update available: {} → {}",
                        app_update::current_version_text(),
                        release.tag
                    );
                    if !self.app_update_background_check {
                        self.status = self.app_update_status.clone();
                    }
                }
                AppUpdateEvent::CheckResult(Err(message)) => {
                    self.app_update_checking = false;
                    if self.app_update_background_check {
                        // Passive startup check: a failure just means no
                        // highlight; keep it invisible.
                    } else {
                        self.app_update_error = Some(message.clone());
                        self.app_update_status = format!("App update check failed: {message}");
                        self.status = self.app_update_status.clone();
                    }
                }
                AppUpdateEvent::DownloadProgress { done, total } => {
                    self.app_update_downloaded = done;
                    self.app_update_total = total;
                    self.app_update_status = match total {
                        Some(total) if total > 0 => format!(
                            "Downloading… {:.1} / {:.1} MiB",
                            done as f64 / 1_048_576.0,
                            total as f64 / 1_048_576.0
                        ),
                        _ => format!("Downloading… {:.1} MiB", done as f64 / 1_048_576.0),
                    };
                }
                AppUpdateEvent::DownloadFinished => {
                    self.app_update_downloading = false;
                    self.app_update_installing = true;
                    self.app_update_status = "Installing… restarting the app".to_owned();
                    self.status = self.app_update_status.clone();
                }
                AppUpdateEvent::Failed { message } => {
                    self.app_update_checking = false;
                    self.app_update_downloading = false;
                    self.app_update_installing = false;
                    self.app_update_error = Some(message.clone());
                    self.app_update_status = format!("App update failed: {message}");
                    self.status = self.app_update_status.clone();
                }
            }
        }
        if keep_rx {
            self.app_update_rx = Some(rx);
        }
        if !self.app_update_checking {
            self.app_update_background_check = false;
        }
    }

    /// Drops every scan entry under the given folders so the next scan
    /// reparses the updated files instead of reusing stale cached data.
    fn prune_scan_folders(&mut self, folders: &BTreeSet<PathBuf>) {
        let Some(scan) = self.scan.as_mut() else {
            return;
        };
        let scan = Arc::make_mut(scan);
        scan.maps.retain(|map| !folders.contains(&map.folder));
        scan.file_meta
            .retain(|path, _| path.parent().is_none_or(|parent| !folders.contains(parent)));
        scan.problems.retain(|issue| {
            issue
                .beatmap
                .parent()
                .is_none_or(|parent| !folders.contains(parent))
        });
        scan.sets = build_sets_for_scan(&scan.maps);
        let expanded_gone = self
            .expanded_map_md5
            .as_ref()
            .is_some_and(|md5| !scan.maps.iter().any(|map| &map.md5 == md5));

        self.retain_selected_maps(|map| !folders.contains(&map.folder));
        if expanded_gone {
            self.expanded_map_md5 = None;
            self.clear_background_preview();
        }
        self.invalidate_scan_caches();
    }

    fn start_oauth_login(&mut self) {
        if self.is_signing_in {
            self.status = "osu! sign-in is already in progress".to_owned();
            return;
        }
        let backend_url = osu_oauth::backend_url();
        let backend = match osu_oauth::validated_backend_base_url(&backend_url) {
            Ok(backend) => backend,
            Err(err) => {
                self.oauth_status = format!("osu! sign-in failed: {err:#}");
                self.status = self.oauth_status.clone();
                return;
            }
        };
        let state = osu_oauth::generate_state();
        let code_verifier = osu_oauth::generate_code_verifier();
        self.oauth_pending_url = Some(osu_oauth::authorize_url(
            &backend,
            &state,
            &osu_oauth::code_challenge_s256(&code_verifier),
        ));
        let (tx, rx) = mpsc::channel();
        self.oauth_rx = Some(rx);
        self.is_signing_in = true;
        self.oauth_status = "Waiting for osu! sign-in in your browser...".to_owned();
        self.status = self.oauth_status.clone();
        std::thread::spawn(move || {
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(30))
                .build();
            let result = match client {
                Ok(client) => osu_oauth::login_with_state_blocking(
                    &client,
                    &backend_url,
                    &state,
                    &code_verifier,
                ),
                Err(err) => Err(err.into()),
            };
            let _ = tx.send(result);
        });
    }

    fn sign_out(&mut self) {
        self.oauth_session = None;
        self.oauth_pending_url = None;
        osu_oauth::clear_oauth_session(&self.osu_root());
        self.oauth_status = "Not signed in with osu! (downloads use the mirror)".to_owned();
        self.status = self.oauth_status.clone();
    }

    fn upsert_repair_log(&mut self, beatmapset_id: i64, status: RepairLogStatus, message: String) {
        upsert_log(&mut self.repair_log, beatmapset_id, status, message);
    }

    fn add_repair_ignores(&mut self, entries: Vec<IgnoredRepairIssue>) -> usize {
        let mut added = 0;
        for entry in entries {
            if !self.repair_ignores.entries.contains(&entry) {
                self.repair_ignores.entries.push(entry);
                added += 1;
            }
        }
        if added > 0
            && let Err(err) = save_repair_ignores(&self.osu_root(), &self.repair_ignores)
        {
            self.status = format!("Repair ignore save failed: {err:#}");
        }
        added
    }

    fn invalidate_scan_caches(&mut self) {
        self.scan_generation += 1;
        self.filtered_cache_key = FilteredCacheKey {
            filters: BeatmapFilters::default(),
            generation: u64::MAX,
            map_count: usize::MAX,
        };
        self.filtered_map_indexes.clear();
        self.filtered_pos_by_map_index.clear();
        self.repair_jobs_cache_key.clear();
        self.repair_jobs_cache.clear();
        // The md5 index keys off the generation, so it goes stale
        // automatically; the collection-contents cache keys off it too.
        self.collection_contents_key = (None, u64::MAX);
    }

    /// md5 → index inside the scan's map list. The index rebuilds when the
    /// scan generation changes and extends incrementally while a scan
    /// streams new maps in, so per-frame inspector/prefetch lookups stay
    /// O(1) even mid-scan.
    fn map_index_for_md5(&mut self, md5: &str) -> Option<usize> {
        if self.md5_index_generation != self.scan_generation {
            self.md5_to_map_index.clear();
            self.md5_index_built_len = 0;
            self.md5_index_generation = self.scan_generation;
        }
        if let Some(scan) = &self.scan
            && self.md5_index_built_len < scan.maps.len()
        {
            self.md5_to_map_index
                .reserve(scan.maps.len() - self.md5_index_built_len);
            let built = self.md5_index_built_len;
            for (offset, map) in scan.maps[built..].iter().enumerate() {
                self.md5_to_map_index
                    .insert(map.md5.clone(), built + offset);
            }
            self.md5_index_built_len = scan.maps.len();
        }
        self.md5_to_map_index.get(md5).copied()
    }

    /// Cached [`collection_backup_info`]: reads the backup file's metadata
    /// (cheap) and only re-parses `collection.db` when the file changed.
    /// Called every frame from several places, so the uncached version
    /// would do disk I/O plus a full parse at display refresh rates.
    fn cached_collection_backup_info(&mut self) -> Option<BackupInfo> {
        let db_path = self.collection_db_path();
        let backup = db_path.as_ref()?.with_extension("db.bak");
        let fingerprint = fs::metadata(&backup).ok().and_then(|meta| {
            meta.modified()
                .ok()
                .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|age| (meta.len(), age.as_secs(), age.subsec_nanos()))
        });
        if self.backup_info_cache_path.as_ref() == Some(&backup)
            && self.backup_info_cache_file == fingerprint
        {
            return self.backup_info_cached.clone();
        }
        let info = collection_backup_info(db_path);
        self.backup_info_cache_path = Some(backup);
        self.backup_info_cache_file = fingerprint;
        self.backup_info_cached = info.clone();
        info
    }

    /// Rebuilds the md5 → map lookup for the currently selected
    /// collection's contents, but only when the selection or the scan
    /// changed. Callers then read `collection_contents_cache` directly
    /// (no per-frame rebuild, no per-frame clone of the whole map).
    fn refresh_collection_contents(&mut self) {
        let key = (self.selected_collection_index, self.scan_generation);
        if self.collection_contents_key == key {
            return;
        }
        self.collection_contents_cache.clear();
        if let (Some(index), Some(scan)) = (self.selected_collection_index, &self.scan)
            && let Some(collection) = self.collections.get(index)
        {
            let wanted: BTreeSet<&str> = collection.hashes.iter().map(String::as_str).collect();
            for map in &scan.maps {
                if wanted.contains(map.md5.as_str()) {
                    self.collection_contents_cache
                        .insert(map.md5.clone(), map.clone());
                }
            }
        }
        self.collection_contents_key = key;
    }

    fn filtered_cache_key(&self) -> FilteredCacheKey {
        // Generation (not just the map count) keys the cache, so any scan
        // mutation refreshes the list even when the count does not change.
        // The count is kept too so the list still grows live while scanning.
        FilteredCacheKey {
            filters: self.filters.clone(),
            generation: self.scan_generation,
            map_count: self.scan.as_ref().map_or(0, |scan| scan.maps.len()),
        }
    }

    fn refresh_filtered_maps(&mut self) {
        let key = self.filtered_cache_key();
        if key == self.filtered_cache_key {
            return;
        }
        // While a scan streams, the only change is the map count growing
        // every frame; a full re-filter pass at 100k maps would cost more
        // per frame than the paint itself, so rebuild in batches (the next
        // generation change rebuilds everything anyway).
        if self.is_scanning
            && key.filters == self.filtered_cache_key.filters
            && key.generation == self.filtered_cache_key.generation
            && key.map_count < self.filtered_cache_key.map_count + FILTER_REBUILD_BATCH
        {
            return;
        }

        self.filtered_map_indexes.clear();
        self.filtered_pos_by_map_index.clear();
        if let Some(scan) = &self.scan {
            let text = self.filters.lowered_text();
            self.filtered_map_indexes
                .extend(scan.maps.iter().enumerate().filter_map(|(index, map)| {
                    self.filters
                        .matches_local_lowered(map, &text)
                        .then_some(index)
                }));
            self.filtered_pos_by_map_index
                .reserve(self.filtered_map_indexes.len());
            for (position, &map_index) in self.filtered_map_indexes.iter().enumerate() {
                self.filtered_pos_by_map_index.insert(map_index, position);
            }
        }
        self.filtered_cache_key = key;
    }

    fn repair_jobs_cache_key(&self) -> String {
        let Some(scan) = &self.scan else {
            return String::new();
        };
        // The opt-out flag is part of the key so toggling the checkbox
        // regroups the jobs immediately, without a rescan.
        format!(
            "{}:{}:{}:{}",
            self.scan_generation,
            scan.maps.len(),
            scan.problems.len(),
            self.repair_ignores.ignore_missing_backgrounds
        )
    }

    /// Rebuilds the repair-jobs cache when the scan changed. While a scan is
    /// streaming, rebuilds are rate-limited to [`REPAIR_JOBS_REBUILD_INTERVAL`]:
    /// with many flagged maps (e.g. deleted backgrounds) the key changes on
    /// every streamed map event, and an O(library) rebuild per frame froze the
    /// UI for the whole scan.
    fn refresh_repair_jobs(&mut self) {
        self.refresh_repair_jobs_limited(false);
    }

    /// Unthrottled rebuild for user-initiated actions that must act on the
    /// current problems (repair all / repair single), even mid-scan.
    fn refresh_repair_jobs_now(&mut self) {
        self.refresh_repair_jobs_limited(true);
    }

    fn refresh_repair_jobs_limited(&mut self, force: bool) {
        let key = self.repair_jobs_cache_key();
        if key == self.repair_jobs_cache_key {
            return;
        }
        if !force
            && self.is_scanning
            && self.repair_jobs_last_rebuild.elapsed() < REPAIR_JOBS_REBUILD_INTERVAL
        {
            return;
        }
        let ignore_missing_backgrounds = self.repair_ignores.ignore_missing_backgrounds;
        self.repair_jobs_cache = self
            .scan
            .as_ref()
            .map(|scan| repair_jobs(scan, ignore_missing_backgrounds))
            .unwrap_or_default();
        self.repair_jobs_cache_key = key;
        self.repair_jobs_last_rebuild = Instant::now();
    }

    fn clear_selection(&mut self) {
        self.selected_maps.clear();
        self.selected_md5s.clear();
    }

    fn select_map(&mut self, map: &LocalBeatmap) {
        if self.selected_md5s.insert(map.md5.clone()) {
            self.selected_maps.push(map.clone());
        }
    }

    fn deselect_md5(&mut self, md5: &str) {
        self.selected_md5s.remove(md5);
        self.selected_maps.retain(|selected| selected.md5 != md5);
    }

    fn retain_selected_maps(&mut self, mut keep: impl FnMut(&LocalBeatmap) -> bool) {
        self.selected_maps.retain(|map| keep(map));
        self.selected_md5s = reconcile_selected_md5s(
            &self.selected_maps,
            &self.collection_missing_hashes,
            &self.selected_md5s,
        );
    }

    /// "Artist - Title [Difficulty] · 5.2★" — one line per map in lists
    /// outside the Library (collection contents).
    fn map_result_label(&self, map: &LocalBeatmap) -> String {
        match map.stars {
            Some(stars) => format!("{} · {}★", map.label(), format_number(stars)),
            None => map.label(),
        }
    }

    fn cache_background(&mut self, path: PathBuf, texture: egui::TextureHandle) {
        if self.background_cache.contains_key(&path) {
            return;
        }
        while self.background_cache.len() >= BACKGROUND_CACHE_LIMIT {
            match self.background_cache_order.first().cloned() {
                Some(oldest) => {
                    self.background_cache_order.remove(0);
                    self.background_cache.remove(&oldest);
                }
                None => break,
            }
        }
        self.background_cache_order.push(path.clone());
        self.background_cache.insert(path, texture);
    }

    fn ensure_background_preview(&mut self, path: &Path, md5: &str) {
        if self.background_preview_path.as_deref() != Some(path) {
            self.background_preview_path = Some(path.to_owned());
            self.background_preview_error = None;

            if let Some(texture) = self.background_cache.get(path).cloned() {
                self.background_preview = Some(texture);
            } else {
                self.background_preview = None;
                self.spawn_background_decode(path);
            }
        }
        // Runs every frame while the inspector is visible, so a decode that
        // was skipped under load is retried as soon as a slot frees up.
        self.prefetch_neighbor_backgrounds(md5);
    }

    fn spawn_background_decode(&mut self, path: &Path) {
        if self.background_cache.contains_key(path)
            || self.background_in_flight.contains(path)
            || self.background_in_flight.len() >= BACKGROUND_MAX_IN_FLIGHT
        {
            return;
        }
        self.background_in_flight.insert(path.to_owned());
        let tx = self.background_load_tx.clone();
        let path = path.to_owned();
        thread::spawn(move || {
            let result = load_background_image(&path);
            let _ = tx.send((path, result));
        });
    }

    /// Decodes the backgrounds around the inspected map ahead of time so
    /// stepping to the next/previous beatmap usually hits the cache instead
    /// of paying a full decode on selection.
    fn prefetch_neighbor_backgrounds(&mut self, md5: &str) {
        let current = match &self.background_preview_path {
            Some(current) => current.clone(),
            None => return,
        };
        // Spend decode slots on the visible preview first.
        if !self.background_cache.contains_key(&current)
            && !self.background_in_flight.contains(&current)
        {
            return;
        }
        for path in self.neighbor_background_paths(md5) {
            if self.background_in_flight.len() >= BACKGROUND_MAX_IN_FLIGHT {
                break;
            }
            self.spawn_background_decode(&path);
        }
    }

    fn neighbor_background_paths(&mut self, md5: &str) -> Vec<PathBuf> {
        let position = self
            .map_index_for_md5(md5)
            .and_then(|map_index| self.filtered_pos_by_map_index.get(&map_index).copied());
        let Some(position) = position else {
            return Vec::new();
        };
        let Some(scan) = &self.scan else {
            return Vec::new();
        };
        let mut paths = Vec::new();
        // Nearest first so the closest maps win when decode slots run out.
        for distance in 1..=BACKGROUND_PREFETCH_RADIUS {
            for index in [
                position.checked_add(distance),
                position.checked_sub(distance),
            ]
            .into_iter()
            .flatten()
            {
                let Some(map_index) = self.filtered_map_indexes.get(index) else {
                    continue;
                };
                if let Some(map) = scan.maps.get(*map_index)
                    && let Some(filename) = &map.background_filename
                {
                    paths.push(map.folder.join(filename));
                }
            }
        }
        paths
    }

    fn clear_background_preview(&mut self) {
        self.background_preview_path = None;
        self.background_preview = None;
        self.background_preview_error = None;
    }

    /// Opens the shared output device on first use and reuses it afterwards.
    fn audio_handle(&mut self) -> Result<rodio::OutputStreamHandle> {
        if self.audio_backend.is_none() {
            let (stream, handle) = rodio::OutputStream::try_default()
                .context("opening the default audio output device")?;
            self.audio_backend = Some(AudioBackend {
                _stream: stream,
                handle,
            });
        }
        Ok(self
            .audio_backend
            .as_ref()
            .expect("backend was just created")
            .handle
            .clone())
    }

    fn start_audio_playback(&mut self, path: &Path) {
        self.audio_player = None;
        let handle = match self.audio_handle() {
            Ok(handle) => handle,
            Err(err) => {
                self.status = format!("Audio playback failed: {err:#}");
                return;
            }
        };
        match AudioPlayer::start(&handle, path, self.audio_volume) {
            Ok(player) => {
                self.status = format!("Playing audio in app: {}", path.display());
                self.audio_player = Some(player);
            }
            Err(err) => {
                // The device may have disappeared (unplugged/default changed):
                // drop the backend so the next attempt reopens it instead of
                // failing against a dead handle forever.
                self.audio_backend = None;
                self.status = format!("Audio playback failed: {err:#}");
            }
        }
    }

    fn toggle_audio_pause(&mut self) {
        let Some(player) = &self.audio_player else {
            return;
        };
        if player.sink.is_paused() {
            player.sink.play();
            self.status = format!("Resumed audio: {}", player.path.display());
        } else {
            player.sink.pause();
            self.status = format!("Paused audio: {}", player.path.display());
        }
    }

    fn stop_audio_playback(&mut self) {
        if let Some(player) = self.audio_player.take() {
            self.status = format!("Stopped audio: {}", player.path.display());
        }
    }

    fn poll_audio_playback(&mut self) {
        let finished = self
            .audio_player
            .as_ref()
            .is_some_and(|player| player.sink.empty());
        if finished && let Some(player) = self.audio_player.take() {
            self.status = format!("Finished audio: {}", player.path.display());
        }
    }

    fn open_map_path(&mut self, path: &Path, label: &str) {
        match open_with_default_app(path) {
            Ok(()) => self.status = format!("Opened {label}: {}", path.display()),
            Err(err) => self.status = format!("Could not open {label}: {err:#}"),
        }
    }
}

/// Rebuilds the selected-hash set after pruning `selected_maps`: kept map
/// hashes plus any still-selected hashes that have no local map (loaded from
/// a collection but absent from the scan). The latter cannot be evaluated by
/// the caller's predicate, so they are preserved rather than silently
/// dropped.
fn reconcile_selected_md5s(
    selected_maps: &[LocalBeatmap],
    missing_hashes: &[String],
    selected_md5s: &BTreeSet<String>,
) -> BTreeSet<String> {
    selected_maps
        .iter()
        .map(|map| map.md5.clone())
        .chain(
            missing_hashes
                .iter()
                .filter(|hash| selected_md5s.contains(*hash))
                .cloned(),
        )
        .collect()
}

fn optional_number(value: Option<f32>) -> String {
    value.map(format_number).unwrap_or_else(|| "—".to_owned())
}

fn mode_label(mode: Option<u8>) -> &'static str {
    // A missing Mode field means osu!std in the .osu format.
    match mode {
        None | Some(0) => "osu!std",
        Some(1) => "Taiko",
        Some(2) => "Catch",
        Some(3) => "Mania",
        _ => "Unknown",
    }
}

/// Decodes the image picked for the Extras background job on a worker
/// thread. The decode doubles as validation — an image osu! cannot load
/// never reaches the Apply step.
fn load_extras_image(path: &Path) -> Result<ExtrasImage> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let decoded = image::load_from_memory(&bytes).context("decoding the image")?;
    let size = (decoded.width(), decoded.height());
    let preview_image = decoded.thumbnail(1200, 675).to_rgba8();
    let preview = egui::ColorImage::from_rgba_unmultiplied(
        [
            preview_image.width() as usize,
            preview_image.height() as usize,
        ],
        preview_image.as_raw(),
    );
    // The content format decides which target files can take the raw bytes
    // unchanged, so it is sniffed from the bytes rather than the filename.
    let ext = match image::guess_format(&bytes) {
        Ok(image::ImageFormat::Jpeg) => "jpg".to_owned(),
        Ok(image::ImageFormat::Png) => "png".to_owned(),
        Ok(image::ImageFormat::WebP) => "webp".to_owned(),
        Ok(image::ImageFormat::Bmp) => "bmp".to_owned(),
        Ok(_) => {
            return Err(anyhow::anyhow!("unsupported image format"));
        }
        Err(err) => return Err(anyhow::anyhow!("detecting image format: {err}")),
    };
    Ok(ExtrasImage {
        bytes: Arc::new(bytes),
        ext,
        preview,
        size,
    })
}

fn load_background_image(path: &Path) -> Result<egui::ColorImage> {
    if let Some(image) = load_background_jpeg_fast(path)? {
        return Ok(image);
    }

    // Backgrounds come from untrusted beatmap files; cap the decode so a
    // hostile image fails with an error instead of OOMing the worker.
    let mut limits = image::io::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(512 * 1024 * 1024);
    let mut reader = image::io::Reader::open(path)
        .with_context(|| format!("opening {}", path.display()))?
        .with_guessed_format()
        .with_context(|| format!("detecting image format for {}", path.display()))?;
    reader.limits(limits);
    let image = reader
        .decode()
        .with_context(|| format!("decoding {}", path.display()))?
        .thumbnail(1200, 675)
        .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        size,
        image.as_raw(),
    ))
}

fn load_background_jpeg_fast(path: &Path) -> Result<Option<egui::ColorImage>> {
    let mut file = fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut decoder = jpeg_decoder::Decoder::new(&mut file);
    decoder
        .read_info()
        .with_context(|| format!("reading jpeg header for {}", path.display()))?;

    let Some(info) = decoder.info() else {
        return Ok(None);
    };
    if !matches!(
        info.pixel_format,
        jpeg_decoder::PixelFormat::RGB24 | jpeg_decoder::PixelFormat::L8
    ) {
        return Ok(None);
    }

    // Decodes at a reduced IDCT size (1/8..1) and reports the actual output
    // dimensions, which can differ from the header size above.
    let (scaled_width, scaled_height) = decoder
        .scale(BACKGROUND_PREVIEW_WIDTH, BACKGROUND_PREVIEW_HEIGHT)
        .with_context(|| format!("configuring jpeg scaling for {}", path.display()))?;
    let pixels = decoder
        .decode()
        .with_context(|| format!("decoding {}", path.display()))?;

    let rgb = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => pixels,
        jpeg_decoder::PixelFormat::L8 => pixels
            .iter()
            .flat_map(|&luminance| [luminance, luminance, luminance])
            .collect(),
        _ => return Ok(None),
    };
    let decoded = image::RgbImage::from_raw(u32::from(scaled_width), u32::from(scaled_height), rgb)
        .with_context(|| format!("decoding {}", path.display()))?;
    let thumbnail = image::DynamicImage::ImageRgb8(decoded)
        .thumbnail(
            u32::from(BACKGROUND_PREVIEW_WIDTH),
            u32::from(BACKGROUND_PREVIEW_HEIGHT),
        )
        .to_rgba8();
    let size = [thumbnail.width() as usize, thumbnail.height() as usize];
    Ok(Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        thumbnail.as_raw(),
    )))
}

fn ffmpeg_executable() -> PathBuf {
    if let Some(path) = std::env::var_os("FFMPEG_PATH") {
        return PathBuf::from(path);
    }

    if let Ok(current_exe) = std::env::current_exe()
        && let Some(app_dir) = current_exe.parent()
    {
        let executable_name = if cfg!(target_os = "windows") {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        for candidate in [
            app_dir.join(executable_name),
            app_dir.join("tools").join(executable_name),
        ] {
            if candidate.is_file() {
                return candidate;
            }
        }
    }

    PathBuf::from("ffmpeg")
}

fn open_with_default_app(path: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .with_context(|| format!("opening {}", path.display()))?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .with_context(|| format!("opening {}", path.display()))?;
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .with_context(|| format!("opening {}", path.display()))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ModeCounts {
    std: usize,
    taiko: usize,
    catch: usize,
    mania: usize,
    unknown: usize,
}

fn count_modes(maps: &[LocalBeatmap]) -> ModeCounts {
    let mut counts = ModeCounts::default();
    for map in maps {
        match map.mode {
            None | Some(0) => counts.std += 1,
            Some(1) => counts.taiko += 1,
            Some(2) => counts.catch += 1,
            Some(3) => counts.mania += 1,
            _ => counts.unknown += 1,
        }
    }
    counts
}

#[derive(Debug, Clone)]
struct DeleteModeSelection {
    taiko: bool,
    catch: bool,
    mania: bool,
}

impl DeleteModeSelection {
    fn any(&self) -> bool {
        self.taiko || self.catch || self.mania
    }

    fn matches(&self, mode: Option<u8>) -> bool {
        match mode {
            Some(1) => self.taiko,
            Some(2) => self.catch,
            Some(3) => self.mania,
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
struct RepairJob {
    beatmapset_id: i64,
    /// "Artist - Title" of the set, from the scan — shown instead of a bare
    /// numeric set id.
    title: Option<String>,
    labels: Vec<String>,
    folders: Vec<PathBuf>,
    issues: Vec<String>,
    /// Asset file names (e.g. `audio.mp3`, `bg.jpg`) that were reported
    /// missing on disk. The repair restores exactly these from the download.
    missing_files: Vec<String>,
    ignore_after_success: Vec<IgnoredRepairIssue>,
}

/// "1 map" / "3 maps" / "20,248 maps" — no "(s)" doc-speak in user-visible
/// strings, and big counts grouped so they read at a glance.
fn plural(count: usize, singular: &str, plural_form: &str) -> String {
    format!(
        "{} {}",
        group_digits(count),
        if count == 1 { singular } else { plural_form }
    )
}

/// 20248 -> "20,248".
fn group_digits(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn matches_visible_filters(filters: &BeatmapFilters, map: &LocalBeatmap) -> bool {
    filters.matches_local(map)
}

fn scan_progress_status(scanned_maps: usize, total_maps: usize, matched_maps: usize) -> String {
    let _ = matched_maps;
    if total_maps == 0 {
        "Reading your Songs folder…".to_owned()
    } else {
        format!(
            "Reading maps… {} of {}",
            group_digits(scanned_maps),
            group_digits(total_maps)
        )
    }
}

/// Removes folders left completely empty by file deletions. Only fully empty
/// directories are removed — anything still holding audio, images, or other
/// maps is left alone. Returns how many folders were removed.
fn remove_empty_folders(folders: impl IntoIterator<Item = PathBuf>) -> usize {
    let unique = folders.into_iter().collect::<BTreeSet<_>>();
    let mut removed = 0;
    for folder in unique {
        let is_empty = fs::read_dir(&folder)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if is_empty && fs::remove_dir(&folder).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn build_sets_for_scan(maps: &[LocalBeatmap]) -> Vec<LocalBeatmapSet> {
    let mut grouped = BTreeMap::<(Option<i64>, PathBuf), Vec<LocalBeatmap>>::new();
    for map in maps {
        grouped
            .entry((map.beatmapset_id, map.folder.clone()))
            .or_default()
            .push(map.clone());
    }
    grouped
        .into_iter()
        .map(|((beatmapset_id, folder), maps)| LocalBeatmapSet {
            beatmapset_id,
            folder,
            maps,
        })
        .collect()
}

fn format_number(value: f32) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if (rounded.fract()).abs() < f32::EPSILON {
        format!("{rounded:.0}")
    } else {
        format!("{rounded:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

fn format_duration(seconds: f32) -> String {
    let total = seconds.round().max(0.0) as u32;
    format!("{}:{:02}", total / 60, total % 60)
}

/// Whether an issue is about a missing background (as opposed to missing
/// audio or a parse warning). Matches the stable message text so scan caches
/// written before issues carried `missing_file` are covered too.
fn is_missing_background_issue(issue: &local::RepairIssue) -> bool {
    issue
        .message
        .to_ascii_lowercase()
        .contains("missing background file")
}

/// The missing-background opt-out checkbox, shared by the sidebar's Advanced
/// section and the Maintenance card. Updates the persisted ignore store in
/// place; returns true when the value changed and the caller should save it.
/// Problems left after the missing-background opt-out (see
/// [`RepairIgnoreStore::ignore_missing_backgrounds`]). Every count, list and
/// repair grouping must go through this so the checkbox takes effect
/// everywhere at once, including on already-cached scans.
fn visible_problems(
    problems: &[local::RepairIssue],
    ignore_missing_backgrounds: bool,
) -> impl Iterator<Item = &local::RepairIssue> {
    problems
        .iter()
        .filter(move |issue| !(ignore_missing_backgrounds && is_missing_background_issue(issue)))
}

fn repair_jobs(scan: &LibraryScan, ignore_missing_backgrounds: bool) -> Vec<RepairJob> {
    let corrupted_paths: BTreeSet<_> = visible_problems(&scan.problems, ignore_missing_backgrounds)
        .filter(|issue| issue.severity == RepairSeverity::MissingRequiredFile)
        .map(|issue| issue.beatmap.clone())
        .collect();
    let mut issue_messages = BTreeMap::<PathBuf, Vec<String>>::new();
    let mut issue_missing_files = BTreeMap::<PathBuf, BTreeSet<String>>::new();
    for issue in visible_problems(&scan.problems, ignore_missing_backgrounds)
        .filter(|issue| issue.severity == RepairSeverity::MissingRequiredFile)
    {
        issue_messages
            .entry(issue.beatmap.clone())
            .or_default()
            .push(issue.message.clone());
        if let Some(file) = &issue.missing_file {
            issue_missing_files
                .entry(issue.beatmap.clone())
                .or_default()
                .insert(file.clone());
        }
    }

    let mut grouped = BTreeMap::<
        i64,
        (
            Vec<String>,
            BTreeSet<PathBuf>,
            Vec<String>,
            BTreeSet<String>,
            Vec<IgnoredRepairIssue>,
        ),
    >::new();

    for map in &scan.maps {
        if !corrupted_paths.contains(&map.path) {
            continue;
        }
        if let Some(beatmapset_id) = map.beatmapset_id {
            let entry = grouped.entry(beatmapset_id).or_default();
            entry.0.push(map.label());
            entry.1.insert(map.folder.clone());
            match issue_missing_files.get(&map.path) {
                // The scan already determined which files are missing; reusing
                // the filenames it attached to the issues keeps this rebuild
                // (which used to run once per streamed map event) free of disk
                // access even when every map in the library is flagged.
                Some(files) => entry.3.extend(files.iter().cloned()),
                // Scan caches written before issues carried their filename:
                // re-derive by checking the referenced files on disk.
                None => {
                    for missing in missing_asset_filenames(map, ignore_missing_backgrounds) {
                        entry.3.insert(missing);
                    }
                }
            }
            for message in issue_messages.get(&map.path).into_iter().flatten() {
                let file = map
                    .path
                    .file_name()
                    .and_then(|file| file.to_str())
                    .unwrap_or("unknown .osu");
                entry.2.push(format!("{file}: {message}"));
                if message
                    .to_ascii_lowercase()
                    .contains("missing background file")
                {
                    entry.3.insert(
                        map.background_filename
                            .clone()
                            .unwrap_or_else(|| file.to_owned()),
                    );
                    entry.4.push(IgnoredRepairIssue {
                        beatmapset_id: map.beatmapset_id,
                        beatmap_id: map.beatmap_id,
                        beatmap_file: file.to_owned(),
                        message: message.clone(),
                    });
                }
            }
        }
    }

    let set_titles: std::collections::HashMap<i64, String> = scan
        .sets
        .iter()
        .filter_map(|set| {
            let id = set.beatmapset_id?;
            let first = set.maps.first()?;
            Some((id, format!("{} - {}", first.artist, first.title)))
        })
        .collect();

    grouped
        .into_iter()
        .map(
            |(beatmapset_id, (labels, folders, issues, missing_files, ignore_after_success))| {
                RepairJob {
                    beatmapset_id,
                    title: set_titles.get(&beatmapset_id).cloned(),
                    labels,
                    folders: folders.into_iter().collect(),
                    issues,
                    missing_files: missing_files.into_iter().collect(),
                    ignore_after_success,
                }
            },
        )
        .collect()
}

/// Asset file names missing for this map, derived by checking the map's own
/// audio/background references on disk. Fallback for scan caches written
/// before [`RepairIssue`] carried `missing_file`; current scans reuse the
/// filenames attached to the issues instead of re-statting every flagged file.
/// Backgrounds are skipped when the missing-background opt-out is set.
fn missing_asset_filenames(map: &LocalBeatmap, ignore_missing_backgrounds: bool) -> Vec<String> {
    let mut missing = Vec::new();
    if let Some(audio) = &map.audio_filename
        && !map.folder.join(audio).exists()
    {
        missing.push(audio.clone());
    }
    if !ignore_missing_backgrounds
        && let Some(background) = &map.background_filename
        && !map.folder.join(background).exists()
    {
        missing.push(background.clone());
    }
    missing
}

fn upsert_log(
    log: &mut Vec<RepairLogEntry>,
    beatmapset_id: i64,
    status: RepairLogStatus,
    message: String,
) {
    if let Some(entry) = log
        .iter_mut()
        .find(|entry| entry.beatmapset_id == beatmapset_id)
    {
        entry.status = status;
        entry.message = message;
    } else {
        log.push(RepairLogEntry {
            beatmapset_id,
            status,
            message,
        });
    }
}

fn run_repair_jobs(
    jobs: Vec<RepairJob>,
    backend_url: String,
    osu_root: String,
    mut oauth_session: Option<OauthSession>,
    tx: mpsc::Sender<RepairEvent>,
) {
    let total = jobs.len();
    let _ = tx.send(RepairEvent::Started { total });
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .unwrap_or_else(|_| reqwest::blocking::Client::new());

    // Refresh the osu! token once up front so every download in this batch can
    // use the official osu! API. On failure the session is dropped and the
    // downloads fall back to the mirror instead of failing the whole batch.
    if oauth_session.is_some()
        && osu_oauth::ensure_access_token(&client, &backend_url, &mut oauth_session).is_ok()
        && let Some(session) = &oauth_session
    {
        let _ = osu_oauth::save_oauth_session(&osu_root, session);
    }

    for (index, job) in jobs.iter().enumerate() {
        let current = index + 1;
        if index > 0 {
            thread::sleep(BEATMAPSET_DOWNLOAD_DELAY);
        }
        let _ = tx.send(RepairEvent::Opening {
            beatmapset_id: job.beatmapset_id,
            index: current,
            total,
        });
        match repair_beatmapset(&client, job, oauth_session.as_ref()) {
            Ok(outcome) => {
                let _ = tx.send(RepairEvent::Repaired {
                    beatmapset_id: job.beatmapset_id,
                    folders: job.folders.clone(),
                    restored_files: outcome.restored_files,
                    download_source: outcome.download_source,
                    ignored_after_success: job.ignore_after_success.clone(),
                });
            }
            Err(err) => {
                let _ = tx.send(RepairEvent::Failed {
                    beatmapset_id: job.beatmapset_id,
                    message: format!("{err:#}"),
                });
            }
        }
    }

    let _ = tx.send(RepairEvent::Finished);
}

#[allow(clippy::too_many_arguments)]
fn run_update_check(
    targets: Vec<updates::CheckTarget>,
    uncheckable: usize,
    backend_url: String,
    osu_root: String,
    mut oauth_session: Option<OauthSession>,
    tx: mpsc::Sender<UpdateCheckEvent>,
    pause: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
) {
    // osu!'s local database caches each map's rank status, so sets osu! will
    // not publish updates for (ranked/approved/qualified) are dropped before
    // any network request. A missing or unreadable osu!.db only means the
    // online check decides — it still skips frozen statuses after the fetch.
    // The root arrives in the portable display form (`%USERPROFILE%\...`);
    // reading a file needs the expanded real path.
    let osu_root_path = expand_prefilled_path(&osu_root);
    let mut db_index_opt: Option<osu_db::OsuDbIndex> = None;
    let mut db_error = None;
    match osu_db::OsuDbIndex::load(&osu_root_path) {
        Ok(db_index) => db_index_opt = Some(db_index),
        Err(err) => db_error = Some(format!("{err:#}")),
    }
    let mut frozen_count = 0usize;
    let targets: Vec<updates::CheckTarget> = targets
        .into_iter()
        .filter(|target| {
            match local_frozen_status(db_index_opt.as_ref(), &target.locals) {
                // Sets without an online id cannot be pre-filtered; the
                // resolved ones are skipped individually in the loop below.
                Some(_status) if target.beatmapset_id.is_some() => {
                    frozen_count += 1;
                    false
                }
                _ => true,
            }
        })
        .collect();

    let total = targets.len();
    let db_note = match db_error {
        Some(err) => Some(format!(
            "osu!.db unavailable: {err} — every set is checked online"
        )),
        None if frozen_count > 0 => Some(format!(
            "skipped {} ranked/approved/qualified/loved sets via osu!.db",
            frozen_count
        )),
        None => None,
    };
    let _ = tx.send(UpdateCheckEvent::Started {
        total,
        uncheckable,
        db_skipped: frozen_count,
        db_note,
    });
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_else(|_| reqwest::blocking::Client::new());

    // Refresh once up front so the whole check can spend the user's own API
    // quota instead of the Worker's. On failure the session is dropped and
    // the Worker serves its app token under the usual rate limits.
    if oauth_session.is_some()
        && osu_oauth::ensure_access_token(&client, &backend_url, &mut oauth_session).is_ok()
        && let Some(session) = &oauth_session
    {
        let _ = osu_oauth::save_oauth_session(&osu_root, session);
    }
    let access_token = oauth_session
        .as_ref()
        .map(|session| session.access_token.clone());
    // Anonymous checks spend the shared app quota: stay inside osu!'s
    // documented 60 req/min. Signed-in checks spend the user's own quota.
    let request_delay = if access_token.is_some() {
        UPDATE_CHECK_DELAY
    } else {
        UPDATE_CHECK_DELAY_ANONYMOUS
    };

    let mut first_request = true;
    for (position, target) in targets.iter().enumerate() {
        // Pause and stop take effect between sets: the in-flight request
        // always finishes first, the next set waits here.
        if !shrink::wait_while_paused(&pause, &cancel) {
            break;
        }
        let done = position + 1;
        if let Some(set_id) = target.beatmapset_id {
            pace_update_requests(&mut first_request, request_delay);
            check_single_set(
                &client,
                &backend_url,
                access_token.as_deref(),
                set_id,
                &target.locals,
                &tx,
            );
        } else {
            // No set id on file: resolve each beatmap id online, then check
            // the discovered sets.
            match updates::resolve_unknown_sets(
                &client,
                &backend_url,
                access_token.as_deref(),
                &target.locals,
            ) {
                Ok((grouped, _unresolved)) => {
                    for (set_id, resolved) in grouped {
                        if let Some(status) = local_frozen_status(db_index_opt.as_ref(), &resolved)
                        {
                            send_db_skipped(&tx, set_id, status);
                            continue;
                        }
                        pace_update_requests(&mut first_request, request_delay);
                        check_single_set(
                            &client,
                            &backend_url,
                            access_token.as_deref(),
                            set_id,
                            &resolved,
                            &tx,
                        );
                    }
                }
                Err(err) => {
                    let _ = tx.send(UpdateCheckEvent::Unavailable {
                        beatmapset_id: None,
                        reason: format!("resolving beatmap ids failed: {err:#}"),
                    });
                }
            }
        }
        let _ = tx.send(UpdateCheckEvent::Checked { done, total });
    }

    let _ = tx.send(UpdateCheckEvent::Finished);
}

fn pace_update_requests(first_request: &mut bool, delay: Duration) {
    if *first_request {
        *first_request = false;
    } else {
        thread::sleep(delay);
    }
}

/// osu!.db rank status of the first local difficulty whose set the update
/// check skips (ranked/approved/qualified/loved), letting the check skip
/// the set without a network request. `None` means "check online as usual".
fn local_frozen_status(
    db_index: Option<&osu_db::OsuDbIndex>,
    locals: &[updates::LocalDiffRef],
) -> Option<u8> {
    let db_index = db_index?;
    locals.iter().find_map(|local| {
        db_index
            .get(&local.md5, &local.osu_filename)
            .filter(|meta| !updates::db_status_can_receive_updates(meta.ranked_status))
            .map(|meta| meta.ranked_status)
    })
}

fn send_db_skipped(tx: &mpsc::Sender<UpdateCheckEvent>, beatmapset_id: i64, status: u8) {
    let name = osu_db::ranked_status_name(status);
    let _ = tx.send(UpdateCheckEvent::Skipped {
        beatmapset_id,
        reason: format!("{name} (osu!.db) — sets with this status are not checked"),
    });
}

fn check_single_set(
    client: &reqwest::blocking::Client,
    backend_url: &str,
    access_token: Option<&str>,
    beatmapset_id: i64,
    locals: &[updates::LocalDiffRef],
    tx: &mpsc::Sender<UpdateCheckEvent>,
) {
    let folders = locals
        .iter()
        .map(|local| local.folder.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    match updates::fetch_set_meta_blocking(client, backend_url, access_token, beatmapset_id) {
        Err(err) => {
            let _ = tx.send(UpdateCheckEvent::Unavailable {
                beatmapset_id: Some(beatmapset_id),
                reason: format!("{err:#}"),
            });
        }
        Ok(None) => {
            let _ = tx.send(UpdateCheckEvent::Unavailable {
                beatmapset_id: Some(beatmapset_id),
                reason: "no longer available online".to_owned(),
            });
        }
        Ok(Some(remote)) => {
            // Ranked, approved, qualified and loved sets are skipped by
            // policy (see `updates::can_receive_updates`): skip the checksum
            // comparison entirely instead of flagging local drift.
            if !updates::can_receive_updates(&remote.status) {
                let _ = tx.send(UpdateCheckEvent::Skipped {
                    beatmapset_id,
                    reason: format!("{} — sets with this status are not checked", remote.status),
                });
                return;
            }
            let title = format!("{} - {}", remote.artist, remote.title);
            let set = updates::detect_outdated(
                beatmapset_id,
                title,
                remote.last_updated.clone(),
                locals,
                &remote,
                folders,
            );
            if set.outdated_count() > 0 {
                let _ = tx.send(UpdateCheckEvent::Found(set));
            }
        }
    }
}

fn run_update_jobs(
    jobs: Vec<updates::UpdateJob>,
    backend_url: String,
    osu_root: String,
    mut oauth_session: Option<OauthSession>,
    tx: mpsc::Sender<UpdateEvent>,
    pause: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
) {
    let total = jobs.len();
    let _ = tx.send(UpdateEvent::Started { total });
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .unwrap_or_else(|_| reqwest::blocking::Client::new());

    if oauth_session.is_some()
        && osu_oauth::ensure_access_token(&client, &backend_url, &mut oauth_session).is_ok()
        && let Some(session) = &oauth_session
    {
        let _ = osu_oauth::save_oauth_session(&osu_root, session);
    }
    let access_token = oauth_session
        .as_ref()
        .map(|session| session.access_token.as_str());

    for (index, job) in jobs.iter().enumerate() {
        // Pause and stop take effect between sets: the in-flight download
        // always finishes first, the next set waits here.
        if !shrink::wait_while_paused(&pause, &cancel) {
            break;
        }
        let current = index + 1;
        if index > 0 {
            thread::sleep(BEATMAPSET_DOWNLOAD_DELAY);
        }
        let _ = tx.send(UpdateEvent::Opening {
            beatmapset_id: job.beatmapset_id,
            index: current,
            total,
        });
        match updates::apply_update_blocking(&client, &backend_url, access_token, job) {
            Ok(outcome) => {
                let _ = tx.send(UpdateEvent::Updated {
                    beatmapset_id: job.beatmapset_id,
                    folders: job.folders.clone(),
                    written: outcome.written_files.len(),
                    removed: outcome.removed_files.len(),
                    download_source: outcome.download_source,
                    checksum_note: outcome.checksum_note,
                });
            }
            Err(err) => {
                let _ = tx.send(UpdateEvent::Failed {
                    beatmapset_id: job.beatmapset_id,
                    message: format!("{err:#}"),
                });
            }
        }
    }

    let _ = tx.send(UpdateEvent::Finished);
}

struct RepairOutcome {
    restored_files: Vec<String>,
    download_source: String,
}

fn repair_beatmapset(
    client: &reqwest::blocking::Client,
    job: &RepairJob,
    oauth_session: Option<&OauthSession>,
) -> Result<RepairOutcome> {
    let temp_path = std::env::temp_dir()
        .join("osu-map-manager-repairs")
        .join(format!("{}.osz", job.beatmapset_id));
    if let Some(parent) = temp_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let access_token = oauth_session.map(|session| session.access_token.as_str());
    let download_source =
        updates::download_beatmapset_file(client, job.beatmapset_id, access_token, &temp_path)?;
    updates::verify_osz(&temp_path)?;
    let mut restored = BTreeSet::new();
    for folder in &job.folders {
        let restored_here = restore_missing_from_osz(&temp_path, folder, &job.missing_files)
            .with_context(|| format!("extracting into {}", folder.display()))?;
        restored.extend(restored_here);
    }
    let restored_files = restored.into_iter().collect::<Vec<_>>();
    verify_repair(job, &restored_files)?;
    Ok(RepairOutcome {
        restored_files,
        download_source,
    })
}

/// Restores only the files flagged as missing (plus any other archive entry
/// whose destination is absent) instead of overwriting the whole song folder,
/// so local scores, edits, and skins are left untouched. Returns the restored
/// file names.
fn restore_missing_from_osz(
    osz_path: &Path,
    folder: &Path,
    missing_files: &[String],
) -> Result<Vec<String>> {
    let wanted = missing_files
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    let file = fs::File::open(osz_path)?;
    let mut archive = zip::ZipArchive::new(file)?;

    fs::create_dir_all(folder)?;
    let mut restored = Vec::new();
    let mut restored_files = 0_usize;
    let mut restored_bytes = 0_u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed_name) = entry.enclosed_name() else {
            continue;
        };
        let file_name = enclosed_name
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        if file_name.is_empty() {
            continue;
        }
        let output_path = folder.join(enclosed_name);
        let destination_missing = !output_path.exists();
        let explicitly_wanted = wanted.contains(&file_name.to_ascii_lowercase());
        if !explicitly_wanted && !destination_missing {
            continue;
        }
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Never clobber an existing file we were not asked to repair.
        if output_path.exists() && !explicitly_wanted {
            continue;
        }
        let mut output = fs::File::create(&output_path)?;
        restored_bytes += io::copy(&mut entry, &mut output)?;
        restored_files += 1;
        updates::check_extract_budget(restored_files, restored_bytes, folder)?;
        restored.push(file_name.to_owned());
    }
    restored.sort();
    restored.dedup();
    Ok(restored)
}

/// Confirms every expected missing file now exists on disk after extraction.
fn verify_repair(job: &RepairJob, restored_files: &[String]) -> Result<()> {
    let restored = restored_files
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    let mut still_missing = Vec::new();
    for missing in &job.missing_files {
        let present_on_disk = job
            .folders
            .iter()
            .any(|folder| folder.join(missing).exists());
        if !present_on_disk && !restored.contains(&missing.to_ascii_lowercase()) {
            still_missing.push(missing.clone());
        }
    }
    if still_missing.is_empty() {
        return Ok(());
    }
    // Missing entries that are only referenced by stale background ignores are
    // tolerated: the repair still fixed everything else.
    if job.missing_files.is_empty() {
        return Ok(());
    }
    anyhow::bail!(
        "download did not contain the missing {}: {}",
        if still_missing.len() == 1 {
            "file"
        } else {
            "files"
        },
        still_missing.join(", ")
    )
}

fn load_repair_ignores(osu_root: &str) -> Result<RepairIgnoreStore> {
    let path = repair_ignore_path(osu_root);
    if !path.exists() {
        return Ok(RepairIgnoreStore::default());
    }
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

fn save_repair_ignores(osu_root: &str, store: &RepairIgnoreStore) -> Result<()> {
    let path = repair_ignore_path(osu_root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(store)?;
    collection::write_atomic(&path, text.as_bytes())
        .with_context(|| format!("writing {}", path.display()))
}

fn repair_ignore_path(osu_root: &str) -> PathBuf {
    app_data_path(osu_root).join("repair_ignores.json")
}

fn load_scan_cache(osu_root: &str) -> Result<Option<LibraryScan>> {
    let path = scan_cache_path(osu_root);
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let cache = match serde_json::from_str::<ScanCacheFile>(&text) {
        Ok(cache) => cache,
        Err(_) => return Ok(None),
    };
    if cache.version != SCAN_CACHE_VERSION {
        return Ok(None);
    }
    Ok(Some(cache.scan))
}

fn save_scan_cache(osu_root: &str, scan: &LibraryScan) -> Result<()> {
    let path = scan_cache_path(osu_root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string(&ScanCacheRef {
        version: SCAN_CACHE_VERSION,
        scan,
    })?;
    collection::write_atomic(&path, text.as_bytes())
        .with_context(|| format!("writing {}", path.display()))
}

fn scan_cache_path(osu_root: &str) -> PathBuf {
    app_data_path(osu_root).join("scan_cache.json")
}

/// `<osu root>/.osu-map-manager/auto_collections.json`: per-collection
/// auto-add filters. A sidecar because `collection.db` is osu!'s native
/// format and cannot carry extra fields.
fn auto_collections_path(osu_root: &str) -> PathBuf {
    app_data_path(osu_root).join("auto_collections.json")
}

/// The "already had this map" baseline: every non-empty md5 in a scan. An
/// absent baseline (never scanned) means the first completed scan treats
/// every map as newly discovered.
fn scan_md5_baseline(scan: Option<&LibraryScan>) -> HashSet<String> {
    scan.map(|scan| {
        scan.maps
            .iter()
            .filter(|map| !map.md5.is_empty())
            .map(|map| map.md5.clone())
            .collect()
    })
    .unwrap_or_default()
}

/// `<osu root>/Skins` when a root is set, for the shrink tab's skin pass.
fn skins_dir_for(osu_root: &str) -> Option<PathBuf> {
    if osu_root.trim().is_empty() {
        return None;
    }
    Some(expand_prefilled_path(osu_root).join("Skins"))
}

/// `<osu root>/.osu-map-manager/skin_cache.json`: fingerprints of the last
/// skin scan, so unchanged skins load without re-decoding their images.
fn skin_cache_path_for(osu_root: &str) -> Option<PathBuf> {
    if osu_root.trim().is_empty() {
        return None;
    }
    Some(app_data_path(osu_root).join("skin_cache.json"))
}

/// Where the shrink tab persists already-shrunk files.
fn shrink_cache_path(osu_root: &str) -> PathBuf {
    app_data_path(osu_root).join("shrink_cache.json")
}

fn extras_backup_dir(osu_root: &str) -> PathBuf {
    app_data_path(osu_root).join("extras-backups")
}

fn extras_cache_path(osu_root: &str) -> PathBuf {
    app_data_path(osu_root).join("extras_cache.json")
}

/// Summarizes the newest rollback manifest in the backups dir. Manifest
/// names are timestamps, so the lexicographic maximum is the newest apply.
fn read_last_extras_job(osu_root: &str) -> Option<LastExtrasJob> {
    let dir = extras_backup_dir(osu_root);
    let newest = fs::read_dir(&dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .map(|entry| entry.path())
        .max()?;
    let bytes = fs::read(&newest).ok()?;
    let manifest: ExtrasManifest = serde_json::from_slice(&bytes).ok()?;
    Some(LastExtrasJob {
        manifest_path: newest,
        when: manifest.when,
        image_name: manifest.image_name,
        folders: manifest.folders.len(),
    })
}

fn app_data_path(osu_root: &str) -> PathBuf {
    let root = if osu_root.trim().is_empty() {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    } else {
        expand_prefilled_path(osu_root)
    };
    root.join(".osu-map-manager")
}

/// Derives the osu! install root from a Songs folder path: its parent when
/// the folder itself is named `Songs` (case-insensitive), otherwise the
/// folder itself. Returns `""` when no Songs folder is set.
fn derive_osu_root(songs_dir: &str) -> String {
    if songs_dir.trim().is_empty() {
        return String::new();
    }
    let songs = expand_prefilled_path(songs_dir);
    let is_songs_folder = songs
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("songs"));
    if is_songs_folder {
        let parent = songs.parent().map(PathBuf::from).unwrap_or(songs);
        return display_prefilled_path(&parent);
    }
    display_prefilled_path(&songs)
}

/// `(len, mtime secs, nanos)` of a file, for change detection between a
/// read and a later write. `None` when the file does not exist.
fn collection_db_fingerprint(path: &Path) -> Option<(u64, u64, u32)> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let age = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((meta.len(), age.as_secs(), age.subsec_nanos()))
}

/// osu! rewrites `collection.db` when it exits; a save landing after that
/// would silently discard the client's version. The write is refused when
/// the file changed since `fingerprint` was taken at load time — the caller
/// asks the user to try again (the next attempt reads the newer file).
fn write_collection_db_checked(
    path: &Path,
    db: &collection::CollectionDb,
    fingerprint: Option<(u64, u64, u32)>,
) -> Result<bool> {
    if collection_db_fingerprint(path) != fingerprint {
        return Ok(false);
    }
    collection::write_db(path, db)?;
    Ok(true)
}

/// osu!lazer keeps its library in a realm database; `collection.db` is a
/// stable-client concept, so a lazer install yields an empty scan and
/// silent no-op saves. Warn instead of pretending everything is fine.
fn looks_like_lazer_root(root: &str) -> bool {
    let root = expand_prefilled_path(root);
    !root.as_os_str().is_empty() && root.join("client.realm").is_file()
}

const LAZER_ROOT_WARNING: &str = "This looks like an osu!lazer install: Map Manager edits the stable client's collection.db, which lazer does not use";

const COLLECTION_DB_CHANGED_NOTE: &str =
    "collection.db changed while saving (osu! may have just exited) — try again";

fn default_osu_root() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        candidates.push(path.join("osu!"));
    }
    if let Some(path) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        candidates.push(path.join("AppData").join("Local").join("osu!"));
    }

    candidates.into_iter().find(|path| path.exists())
}

fn display_prefilled_path(path: &Path) -> String {
    if let Some(user_profile) = std::env::var_os("USERPROFILE").map(PathBuf::from)
        && let Ok(suffix) = path.strip_prefix(&user_profile)
    {
        let suffix = suffix.display().to_string();
        return if suffix.is_empty() {
            "%USERPROFILE%".to_owned()
        } else {
            format!("%USERPROFILE%\\{suffix}")
        };
    }

    path.display().to_string()
}

fn expand_prefilled_path(path: &str) -> PathBuf {
    let path = path.trim();
    if let Some(user_profile) = std::env::var_os("USERPROFILE")
        && let Some(suffix) = path.strip_prefix("%USERPROFILE%")
    {
        let suffix = suffix.trim_start_matches(['\\', '/']);
        return PathBuf::from(user_profile).join(suffix);
    }
    if let Some(rest) = path.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with(['/', '\\']))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        let suffix = rest.trim_start_matches(['\\', '/']);
        return PathBuf::from(home).join(suffix);
    }

    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_osz(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, bytes) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut writer, bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn background_decode_rejects_oversized_images() {
        let dir = unique_temp_dir("bg-limits");
        let path = dir.join("huge.png");
        // 20000x1: the header claims a width past the decode cap, so the
        // limits check must fire before any pixel row is decoded.
        let img = image::RgbaImage::from_raw(20_000, 1, vec![0; 20_000 * 4]).unwrap();
        img.save(&path).unwrap();
        let err = load_background_image(&path).unwrap_err();
        assert!(
            format!("{err:#}").to_lowercase().contains("limit"),
            "expected a limits error, got: {err:#}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn osu_root_derives_from_songs_folder() {
        assert_eq!(derive_osu_root(""), "");
        assert_eq!(
            derive_osu_root("C:\\Games\\osu!\\Songs"),
            "C:\\Games\\osu!".to_owned()
        );
        assert_eq!(
            derive_osu_root("C:\\Games\\osu!\\songs"),
            "C:\\Games\\osu!".to_owned()
        );
        // A folder that is not named `Songs` is its own root.
        assert_eq!(
            derive_osu_root("C:\\Games\\osu!"),
            "C:\\Games\\osu!".to_owned()
        );
    }

    #[test]
    fn collection_write_refuses_after_external_change() {
        let dir = std::env::temp_dir().join(format!(
            "osu-map-manager-db-guard-{}",
            collection_db_fingerprint(&std::env::temp_dir())
                .map(|f| f.1)
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("collection.db");

        let mut v1 = collection::CollectionDb::empty();
        collection::upsert_collection_hashes(&mut v1, "v1", vec!["a".to_owned()]);
        collection::write_db(&path, &v1).unwrap();
        let fingerprint = collection_db_fingerprint(&path);

        // An external writer (osu! exit-save) lands between the load and
        // the app's write, with different content on top.
        let mut external = collection::CollectionDb::empty();
        collection::upsert_collection_hashes(
            &mut external,
            "from-osu",
            vec!["a".to_owned(), "b".to_owned()],
        );
        collection::write_db(&path, &external).unwrap();

        let mut mine = collection::CollectionDb::empty();
        collection::upsert_collection_hashes(&mut mine, "mine", vec!["c".to_owned()]);
        assert!(!write_collection_db_checked(&path, &mine, fingerprint).unwrap());
        // The external version survived the refused write.
        let loaded = collection::load_collection_db(&path).unwrap();
        assert_eq!(loaded.collections[0].name, "from-osu");

        // With the current fingerprint the write goes through.
        let fresh = collection_db_fingerprint(&path);
        assert!(write_collection_db_checked(&path, &mine, fresh).unwrap());
        let loaded = collection::load_collection_db(&path).unwrap();
        assert_eq!(loaded.collections[0].name, "mine");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn lazer_roots_are_recognized() {
        let dir = std::env::temp_dir().join(format!(
            "osu-map-manager-lazer-{}",
            collection_db_fingerprint(&std::env::temp_dir())
                .map(|f| f.1)
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let root = dir.display().to_string();
        assert!(!looks_like_lazer_root(&root));
        fs::write(dir.join("client.realm"), b"realm").unwrap();
        assert!(looks_like_lazer_root(&root));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_fully_empty_folders_are_removed() {
        let root = unique_temp_dir("osu-empty-folders");
        let empty = root.join("empty-set");
        let kept = root.join("has-audio");
        fs::create_dir_all(&empty).unwrap();
        fs::create_dir_all(&kept).unwrap();
        fs::write(kept.join("audio.mp3"), b"audio").unwrap();

        let removed = remove_empty_folders(vec![empty.clone(), kept.clone(), root.join("gone")]);

        assert_eq!(removed, 1);
        assert!(!empty.exists());
        assert!(kept.exists());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn selected_missing_hashes_survive_pruning() {
        let map = |md5: &str| LocalBeatmap {
            md5: md5.to_owned(),
            ..Default::default()
        };
        // Simulates `retain_selected_maps` keeping only "kept".
        let retained = vec![map("kept")];
        let missing = vec![
            "missing-selected".to_owned(),
            "missing-unselected".to_owned(),
        ];
        let selected: BTreeSet<String> = ["kept", "dropped", "missing-selected"]
            .iter()
            .map(|hash| hash.to_string())
            .collect();

        let reconciled = reconcile_selected_md5s(&retained, &missing, &selected);

        assert!(reconciled.contains("kept"));
        // Still selected but absent from the scan: preserved.
        assert!(reconciled.contains("missing-selected"));
        // Pruned map / never selected: gone.
        assert!(!reconciled.contains("dropped"));
        assert!(!reconciled.contains("missing-unselected"));
    }

    #[test]
    fn repair_restores_only_missing_files_without_clobbering() {
        let root = unique_temp_dir("osu-repair-restore");
        let osz = root.join("123.osz");
        write_test_osz(
            &osz,
            &[
                ("audio.mp3", b"audio-bytes"),
                ("bg.jpg", b"bg-bytes"),
                ("existing.osu", b"new-osu-bytes"),
            ],
        );
        let folder = root.join("song-folder");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("existing.osu"), b"local-osu-bytes").unwrap();

        let restored = restore_missing_from_osz(&osz, &folder, &["audio.mp3".to_owned()]).unwrap();

        // The requested file plus any other archive entry absent on disk.
        assert_eq!(restored, vec!["audio.mp3".to_owned(), "bg.jpg".to_owned()]);
        assert_eq!(fs::read(folder.join("audio.mp3")).unwrap(), b"audio-bytes");
        assert_eq!(fs::read(folder.join("bg.jpg")).unwrap(), b"bg-bytes");
        // Present files are left untouched even when the archive has them.
        assert_eq!(
            fs::read(folder.join("existing.osu")).unwrap(),
            b"local-osu-bytes"
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn repair_rejects_non_archive_downloads() {
        let root = unique_temp_dir("osu-repair-verify");
        let bad = root.join("bad.osz");
        fs::write(&bad, b"not a zip file at all, just an error page...").unwrap();
        assert!(updates::verify_osz(&bad).is_err());

        let tiny = root.join("tiny.osz");
        fs::write(&tiny, b"PK").unwrap();
        assert!(updates::verify_osz(&tiny).is_err());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn jpeg_fast_path_matches_scaled_output_size() {
        use image::ImageEncoder;

        let root = unique_temp_dir("osu-bg-jpeg");
        // Large enough that the decoder's reduced IDCT size kicks in, which
        // used to mismatch the reported image dimensions.
        let (width, height) = (2000_u32, 1500_u32);
        let rgb = vec![128_u8; (width * height * 3) as usize];
        let path = root.join("bg.jpg");
        let file = fs::File::create(&path).unwrap();
        image::codecs::jpeg::JpegEncoder::new(file)
            .write_image(&rgb, width, height, image::ColorType::Rgb8)
            .unwrap();

        let image = load_background_image(&path).unwrap();
        assert!(image.width() <= BACKGROUND_PREVIEW_WIDTH as usize);
        assert!(image.height() <= BACKGROUND_PREVIEW_HEIGHT as usize);
        assert!(!image.pixels.is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn mode_counts_treat_missing_mode_as_std() {
        let map_with = |mode: Option<u8>| LocalBeatmap {
            path: Default::default(),
            folder: Default::default(),
            md5: Default::default(),
            beatmap_id: None,
            beatmapset_id: None,
            artist: String::new(),
            title: String::new(),
            source: String::new(),
            creator: String::new(),
            version: String::new(),
            tags: String::new(),
            audio_filename: None,
            background_filename: None,
            mode,
            has_mode_field: mode.is_some(),
            ar: None,
            cs: None,
            od: None,
            hp: None,
            stars: None,
            bpm: None,
            length_seconds: None,
            circles: 0,
            sliders: 0,
        };
        let maps = vec![
            map_with(None),
            map_with(Some(0)),
            map_with(Some(1)),
            map_with(Some(3)),
            map_with(Some(9)),
        ];
        let counts = count_modes(&maps);
        assert_eq!(counts.std, 2);
        assert_eq!(counts.taiko, 1);
        assert_eq!(counts.mania, 1);
        assert_eq!(counts.unknown, 1);
        assert_eq!(mode_label(None), "osu!std");
    }

    #[test]
    fn repair_reports_files_absent_from_download() {
        let root = unique_temp_dir("osu-repair-missing");
        let folder = root.join("song-folder");
        fs::create_dir_all(&folder).unwrap();
        let job = RepairJob {
            beatmapset_id: 42,
            title: None,
            labels: Vec::new(),
            folders: vec![folder],
            issues: Vec::new(),
            missing_files: vec!["gone.mp3".to_owned()],
            ignore_after_success: Vec::new(),
        };
        let err = verify_repair(&job, &[]).unwrap_err();
        assert!(err.to_string().contains("gone.mp3"));

        let _ = fs::remove_dir_all(root);
    }

    fn flagged_scan(folder: &Path, osu_path: &Path, missing_file: Option<String>) -> LibraryScan {
        let map = LocalBeatmap {
            path: osu_path.to_owned(),
            folder: folder.to_owned(),
            md5: "map-md5".into(),
            beatmapset_id: Some(12345),
            background_filename: Some("bg.jpg".into()),
            ..Default::default()
        };
        LibraryScan {
            maps: vec![map],
            problems: vec![local::RepairIssue {
                beatmap: osu_path.to_owned(),
                message: "Missing background file: bg.jpg".into(),
                severity: RepairSeverity::MissingRequiredFile,
                missing_file,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn repair_jobs_reuse_issue_carried_filenames_without_disk_checks() {
        // The background exists on disk here; the issue still claims it was
        // missing at scan time. Grouping must trust the scan's verdict (the
        // disk-stating fallback would find nothing to restore).
        let root = unique_temp_dir("osu-repair-carried");
        let folder = root.join("12345 (Artist - Title)");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("bg.jpg"), b"jpg").unwrap();
        let osu_path = folder.join("Artist - Title (Mapper) [Normal].osu");
        fs::write(&osu_path, b"osu file format v14").unwrap();

        let jobs = repair_jobs(
            &flagged_scan(&folder, &osu_path, Some("bg.jpg".into())),
            false,
        );

        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].beatmapset_id, 12345);
        assert_eq!(jobs[0].missing_files, vec!["bg.jpg".to_owned()]);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn repair_jobs_fall_back_to_disk_for_caches_without_carried_filenames() {
        // Scan caches written before issues carried their filename: the file
        // really is gone, and the stat-based fallback must recover its name.
        let root = unique_temp_dir("osu-repair-fallback");
        let folder = root.join("12345 (Artist - Title)");
        fs::create_dir_all(&folder).unwrap();
        let osu_path = folder.join("Artist - Title (Mapper) [Normal].osu");
        fs::write(&osu_path, b"osu file format v14").unwrap();

        let jobs = repair_jobs(&flagged_scan(&folder, &osu_path, None), false);

        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].missing_files, vec!["bg.jpg".to_owned()]);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ignoring_backgrounds_hides_those_issues_from_repair_grouping() {
        let root = unique_temp_dir("osu-repair-ignore-bg");
        let folder = root.join("12345 (Artist - Title)");
        fs::create_dir_all(&folder).unwrap();
        let osu_path = folder.join("Artist - Title (Mapper) [Normal].osu");
        fs::write(&osu_path, b"osu file format v14").unwrap();

        // Background-only issue: with the opt-out on there is nothing to
        // repair, so no job is built at all.
        let background_only = flagged_scan(&folder, &osu_path, Some("bg.jpg".into()));
        assert!(repair_jobs(&background_only, true).is_empty());
        assert_eq!(repair_jobs(&background_only, false).len(), 1);

        // Audio + background missing on one map: the job keeps only the audio.
        let map = LocalBeatmap {
            path: osu_path.clone(),
            folder: folder.clone(),
            md5: "map-md5".into(),
            beatmapset_id: Some(12345),
            audio_filename: Some("audio.mp3".into()),
            background_filename: Some("bg.jpg".into()),
            ..Default::default()
        };
        let scan = LibraryScan {
            maps: vec![map],
            problems: vec![
                local::RepairIssue {
                    beatmap: osu_path.clone(),
                    message: "Missing audio file: audio.mp3".into(),
                    severity: RepairSeverity::MissingRequiredFile,
                    missing_file: Some("audio.mp3".into()),
                },
                local::RepairIssue {
                    beatmap: osu_path.clone(),
                    message: "Missing background file: bg.jpg".into(),
                    severity: RepairSeverity::MissingRequiredFile,
                    missing_file: Some("bg.jpg".into()),
                },
            ],
            ..Default::default()
        };
        let jobs = repair_jobs(&scan, true);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].missing_files, vec!["audio.mp3".to_owned()]);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn visible_problems_drop_only_background_issues() {
        let problems = vec![
            local::RepairIssue {
                beatmap: PathBuf::from("a.osu"),
                message: "Missing audio file: audio.mp3".into(),
                severity: RepairSeverity::MissingRequiredFile,
                missing_file: Some("audio.mp3".into()),
            },
            local::RepairIssue {
                beatmap: PathBuf::from("b.osu"),
                message: "Missing background file: bg.jpg".into(),
                severity: RepairSeverity::MissingRequiredFile,
                missing_file: Some("bg.jpg".into()),
            },
            local::RepairIssue {
                beatmap: PathBuf::from("c.osu"),
                message: "Timed out parsing map file after 8 seconds".into(),
                severity: RepairSeverity::ParseWarning,
                missing_file: None,
            },
        ];

        assert_eq!(visible_problems(&problems, false).count(), 3);
        let visible: Vec<_> = visible_problems(&problems, true)
            .map(|issue| issue.message.clone())
            .collect();
        assert_eq!(
            visible,
            vec![
                "Missing audio file: audio.mp3".to_owned(),
                "Timed out parsing map file after 8 seconds".to_owned()
            ]
        );
    }

    #[test]
    fn ignore_store_defaults_and_round_trips_background_flag() {
        // Old repair_ignores.json without the flag keeps loading.
        let old: RepairIgnoreStore = serde_json::from_str(r#"{"entries":[]}"#).unwrap();
        assert!(!old.ignore_missing_backgrounds);

        let store = RepairIgnoreStore {
            ignore_missing_backgrounds: true,
            ..Default::default()
        };
        let text = serde_json::to_string(&store).unwrap();
        let parsed: RepairIgnoreStore = serde_json::from_str(&text).unwrap();
        assert!(parsed.ignore_missing_backgrounds);
    }
}
