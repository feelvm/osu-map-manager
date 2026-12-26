//! Beginner-friendly collection filters.
//!
//! Instead of free-form `field<operator>value` rows, the UI offers one
//! control per idea: text boxes for words (artist, title, mapper, ...),
//! min/max sliders for numbers (stars, AR, ...), text boxes for the song
//! length, and a dropdown for the game mode.

use serde::{Deserialize, Serialize};

use crate::local::LocalBeatmap;

/// Full slider bounds for every numeric filter, shared by the UI and matching.
pub const STARS_RANGE: (f32, f32) = (0.0, 12.0);
pub const AR_RANGE: (f32, f32) = (0.0, 11.0);
pub const CS_RANGE: (f32, f32) = (0.0, 10.0);
pub const OD_RANGE: (f32, f32) = (0.0, 11.0);
pub const HP_RANGE: (f32, f32) = (0.0, 10.0);
pub const BPM_RANGE: (f32, f32) = (0.0, 350.0);

/// Closed numeric range picked with min/max sliders. Disabled means "any".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RangeFilter {
    pub enabled: bool,
    pub min: f32,
    pub max: f32,
}

impl RangeFilter {
    pub const fn new(min: f32, max: f32) -> Self {
        Self {
            enabled: false,
            min,
            max,
        }
    }

    /// Narrowed below the full `bounds`? Only a narrowed range constrains
    /// anything — the UI enables a range exactly while it is narrowed, so a
    /// full-width range never silently hides maps with unknown values.
    pub fn is_narrowed(&self, bounds: (f32, f32)) -> bool {
        self.min > bounds.0 || self.max < bounds.1
    }

    /// Keeps `enabled` in step with the handles: on while narrowed, off at
    /// the full range.
    pub fn sync_enabled(&mut self, bounds: (f32, f32)) {
        self.enabled = self.is_narrowed(bounds);
    }

    /// Repairs ranges that cannot be edited sensibly: a disabled range
    /// always spans the full `bounds` (older saves and `Default` store a
    /// disabled 0–0, which made the minimum snap back to 0), and an enabled
    /// one is clamped into `bounds` with `min <= max`.
    pub fn normalize(&mut self, bounds: (f32, f32)) {
        if !self.enabled || !self.min.is_finite() || !self.max.is_finite() {
            self.reset(bounds);
            return;
        }
        self.min = self.min.clamp(bounds.0, bounds.1);
        self.max = self.max.clamp(self.min, bounds.1);
        self.sync_enabled(bounds);
    }

    /// Back to "any value".
    pub fn reset(&mut self, bounds: (f32, f32)) {
        self.min = bounds.0;
        self.max = bounds.1;
        self.enabled = false;
    }

    pub fn matches(&self, value: Option<f32>) -> bool {
        if !self.enabled {
            return true;
        }
        value.is_some_and(|value| value >= self.min && value <= self.max)
    }

    /// osu!web-style tokens (`stars>=6 stars<=8`). Only emitted when enabled
    /// and narrowed: a full-range filter constrains nothing worth showing.
    fn tokens(&self, key: &str, full: (f32, f32)) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }
        if self.min <= full.0 && self.max >= full.1 {
            return Vec::new();
        }
        let mut tokens = Vec::new();
        if self.min > full.0 {
            tokens.push(format!("{key}>={}", trim_number(self.min)));
        }
        if self.max < full.1 {
            tokens.push(format!("{key}<={}", trim_number(self.max)));
        }
        tokens
    }
}

fn trim_number(value: f32) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Game mode picked from a dropdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ModeFilter {
    /// The default: showing every mode means a taiko/catch/mania player's
    /// first scan is not silently missing most of their library.
    #[default]
    Any,
    Osu,
    Taiko,
    Catch,
    Mania,
}

impl ModeFilter {
    pub fn token(self) -> Option<&'static str> {
        match self {
            Self::Osu => Some("osu"),
            Self::Any => None,
            Self::Taiko => Some("taiko"),
            Self::Catch => Some("catch"),
            Self::Mania => Some("mania"),
        }
    }

    pub fn matches(self, mode: Option<u8>) -> bool {
        match self {
            Self::Any => true,
            // A missing Mode field means osu!std in the .osu format.
            Self::Osu => mode.unwrap_or(0) == 0,
            Self::Taiko => mode == Some(1),
            Self::Catch => mode == Some(2),
            Self::Mania => mode == Some(3),
        }
    }
}

/// All collection filters. Text is matched case-insensitively when non-empty;
/// the song length bounds are typed in seconds and ignored when blank or
/// invalid.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BeatmapFilters {
    /// Quick search: every whitespace-separated word must appear in the
    /// artist, title, source, mapper, difficulty name or tags.
    #[serde(default)]
    pub text: String,
    pub artist: String,
    pub title: String,
    pub mapper: String,
    pub difficulty: String,
    pub tag: String,
    pub length_min: String,
    pub length_max: String,
    pub stars: RangeFilter,
    pub ar: RangeFilter,
    pub cs: RangeFilter,
    pub od: RangeFilter,
    pub hp: RangeFilter,
    pub bpm: RangeFilter,
    pub mode: ModeFilter,
}

impl BeatmapFilters {
    /// Every range starts disabled: an enabled filter hides maps whose value
    /// is unknown (e.g. a failed star calculation), and a default that hides
    /// maps without showing as an active filter reads as "maps went missing".
    pub fn with_full_ranges() -> Self {
        Self {
            stars: RangeFilter::new(STARS_RANGE.0, STARS_RANGE.1),
            ar: RangeFilter::new(AR_RANGE.0, AR_RANGE.1),
            cs: RangeFilter::new(CS_RANGE.0, CS_RANGE.1),
            od: RangeFilter::new(OD_RANGE.0, OD_RANGE.1),
            hp: RangeFilter::new(HP_RANGE.0, HP_RANGE.1),
            bpm: RangeFilter::new(BPM_RANGE.0, BPM_RANGE.1),
            ..Self::default()
        }
    }

    /// Normalizes every range (see [`RangeFilter::normalize`]).
    pub fn normalize_ranges(&mut self) {
        self.stars.normalize(STARS_RANGE);
        self.ar.normalize(AR_RANGE);
        self.cs.normalize(CS_RANGE);
        self.od.normalize(OD_RANGE);
        self.hp.normalize(HP_RANGE);
        self.bpm.normalize(BPM_RANGE);
    }

    /// Any filter that actually narrows the library?
    pub fn is_active(&self) -> bool {
        !self.text.trim().is_empty()
            || !self.artist.trim().is_empty()
            || !self.title.trim().is_empty()
            || !self.mapper.trim().is_empty()
            || !self.difficulty.trim().is_empty()
            || !self.tag.trim().is_empty()
            || parse_bound(&self.length_min).is_some()
            || parse_bound(&self.length_max).is_some()
            || self.stars.enabled
            || self.ar.enabled
            || self.cs.enabled
            || self.od.enabled
            || self.hp.enabled
            || self.bpm.enabled
            || self.mode != ModeFilter::Any
    }

    pub fn matches_local(&self, map: &LocalBeatmap) -> bool {
        self.matches_local_lowered(map, &self.lowered_text())
    }

    /// Lowercases the text needles once so a full-library refresh pays 5
    /// allocations total instead of 5 per map.
    pub fn lowered_text(&self) -> LoweredTextQueries {
        LoweredTextQueries {
            words: self
                .text
                .split_whitespace()
                .map(str::to_lowercase)
                .collect(),
            artist: lowered_needle(&self.artist),
            title: lowered_needle(&self.title),
            mapper: lowered_needle(&self.mapper),
            difficulty: lowered_needle(&self.difficulty),
            tag: lowered_needle(&self.tag),
        }
    }

    pub fn matches_local_lowered(&self, map: &LocalBeatmap, text: &LoweredTextQueries) -> bool {
        text.words.iter().all(|word| {
            contains_lowered(&map.artist, word)
                || contains_lowered(&map.title, word)
                || contains_lowered(&map.source, word)
                || contains_lowered(&map.creator, word)
                || contains_lowered(&map.version, word)
                || contains_lowered(&map.tags, word)
        }) && contains_lowered(&map.artist, &text.artist)
            && contains_lowered(&map.title, &text.title)
            && contains_lowered(&map.creator, &text.mapper)
            && contains_lowered(&map.version, &text.difficulty)
            && contains_lowered(&map.tags, &text.tag)
            && within_length(map.length_seconds, &self.length_min, &self.length_max)
            && self.stars.matches(map.stars)
            && self.ar.matches(map.ar)
            && self.cs.matches(map.cs)
            && self.od.matches(map.od)
            && self.hp.matches(map.hp)
            && self.bpm.matches(map.bpm)
            && self.mode.matches(map.mode)
    }

    pub fn clear_all(&mut self) {
        // Reset to defaults (any mode), not to a specific mode: Clear means
        // "start over", matching the initial filter state.
        let fresh = Self::with_full_ranges();
        self.text.clear();
        self.artist.clear();
        self.title.clear();
        self.mapper.clear();
        self.difficulty.clear();
        self.tag.clear();
        self.length_min.clear();
        self.length_max.clear();
        self.stars = fresh.stars;
        self.ar = fresh.ar;
        self.cs = fresh.cs;
        self.od = fresh.od;
        self.hp = fresh.hp;
        self.bpm = fresh.bpm;
        self.mode = fresh.mode;
    }

    /// osu!web-style text for the active filters, shown read-only in the UI.
    pub fn to_osu_search(&self) -> String {
        let mut tokens = Vec::new();
        tokens.extend(self.text.split_whitespace().map(quote_if_needed));
        push_text_token(&mut tokens, "artist", &self.artist);
        push_text_token(&mut tokens, "title", &self.title);
        push_text_token(&mut tokens, "creator", &self.mapper);
        push_text_token(&mut tokens, "difficulty", &self.difficulty);
        push_text_token(&mut tokens, "tag", &self.tag);
        if let Some(min) = parse_bound(&self.length_min) {
            tokens.push(format!("length>={}", trim_number(min)));
        }
        if let Some(max) = parse_bound(&self.length_max) {
            tokens.push(format!("length<={}", trim_number(max)));
        }
        tokens.extend(self.stars.tokens("stars", STARS_RANGE));
        tokens.extend(self.ar.tokens("ar", AR_RANGE));
        tokens.extend(self.cs.tokens("cs", CS_RANGE));
        tokens.extend(self.od.tokens("od", OD_RANGE));
        tokens.extend(self.hp.tokens("hp", HP_RANGE));
        tokens.extend(self.bpm.tokens("bpm", BPM_RANGE));
        if let Some(mode) = self.mode.token() {
            tokens.push(format!("mode={mode}"));
        }
        tokens.join(" ")
    }
}

/// Pre-lowered text needles for one refresh pass (see `lowered_text`).
#[derive(Debug, Clone, Default)]
pub struct LoweredTextQueries {
    /// Quick-search words, each matched against every text field.
    pub words: Vec<String>,
    pub artist: String,
    pub title: String,
    pub mapper: String,
    pub difficulty: String,
    pub tag: String,
}

fn lowered_needle(needle: &str) -> String {
    needle.trim().to_lowercase()
}

fn contains_lowered(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    // Allocation-free ASCII path: case-insensitive byte search matches
    // exactly what `to_lowercase` does when both sides are ASCII. Only
    // when that misses and the haystack carries non-ASCII characters do we
    // pay for a full Unicode lowercase (İ, ß and friends fold differently).
    if needle_lower.is_ascii() {
        return ascii_contains_ignore_case(haystack, needle_lower)
            || (!haystack.is_ascii() && haystack.to_lowercase().contains(needle_lower));
    }
    haystack.to_lowercase().contains(needle_lower)
}

/// Case-insensitive substring search over bytes, without allocating.
/// Multi-byte UTF-8 sequences never contain ASCII bytes, so byte matching
/// cannot cross a character boundary.
fn ascii_contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    let haystack = haystack.as_bytes();
    let needle = needle_lower.as_bytes();
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let fold = |byte: u8| byte.to_ascii_lowercase();
    let first = fold(needle[0]);
    // A match can only start where the whole needle still fits.
    let last_start = haystack.len() - needle.len();
    let mut start = 0;
    while let Some(offset) = haystack[start..=last_start]
        .iter()
        .position(|&byte| fold(byte) == first)
    {
        let at = start + offset;
        if haystack[at..at + needle.len()]
            .iter()
            .zip(needle)
            .all(|(hay, nee)| fold(*hay) == fold(*nee))
        {
            return true;
        }
        start = at + 1;
    }
    false
}

fn parse_bound(text: &str) -> Option<f32> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    text.parse::<f32>().ok().filter(|value| value.is_finite())
}

fn within_length(length_seconds: Option<f32>, min_text: &str, max_text: &str) -> bool {
    let min = parse_bound(min_text);
    let max = parse_bound(max_text);
    if min.is_none() && max.is_none() {
        return true;
    }
    let Some(length) = length_seconds else {
        return false;
    };
    min.is_none_or(|min| length >= min) && max.is_none_or(|max| length <= max)
}

fn push_text_token(tokens: &mut Vec<String>, key: &str, value: &str) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    tokens.push(format!("{key}={}", quote_if_needed(value)));
}

fn quote_if_needed(value: &str) -> String {
    if value.contains(' ') || value.contains('/') || value.contains('"') {
        format!("\"{}\"", value.replace('"', "\\\""))
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filters() -> BeatmapFilters {
        BeatmapFilters::with_full_ranges()
    }

    #[test]
    fn builds_readable_osu_query() {
        let mut query = filters();
        query.artist = "Camellia".into();
        query.stars.enabled = true;
        query.stars.min = 5.5;
        query.mode = ModeFilter::Osu;

        assert_eq!(query.to_osu_search(), "artist=Camellia stars>=5.5 mode=osu");
    }

    #[test]
    fn default_filters_match_every_map() {
        let query = filters();
        assert!(!query.stars.enabled);
        assert!(!query.ar.enabled);
        assert!(!query.cs.enabled);
        assert!(!query.od.enabled);
        assert!(!query.is_active());
        // "Any mode" is the default so non-std players see their whole library.
        assert_eq!(query.mode, ModeFilter::Any);

        let map = LocalBeatmap {
            artist: "Camellia".into(),
            mode: None,
            stars: Some(5.0),
            ar: Some(9.0),
            cs: Some(4.0),
            ..Default::default()
        };
        assert!(query.matches_local(&map));

        // Nothing is narrowed by default, so unknown values still show.
        let unknown_stars = LocalBeatmap {
            mode: None,
            ar: Some(9.0),
            cs: Some(4.0),
            ..Default::default()
        };
        assert!(query.matches_local(&unknown_stars));

        // An enabled (narrowed) range hides unknown values again.
        let mut narrowed = filters();
        narrowed.stars.min = 1.0;
        narrowed.stars.sync_enabled(STARS_RANGE);
        assert!(narrowed.stars.enabled);
        assert!(narrowed.is_active());
        assert!(!narrowed.matches_local(&unknown_stars));
        narrowed.stars.reset(STARS_RANGE);
        assert!(!narrowed.stars.enabled);

        let taiko = LocalBeatmap {
            mode: Some(1),
            stars: Some(5.0),
            ar: Some(9.0),
            cs: Some(4.0),
            ..Default::default()
        };
        assert!(query.matches_local(&taiko));

        // Picking a mode excludes the others again.
        let mut osu_only = filters();
        osu_only.mode = ModeFilter::Osu;
        assert!(!osu_only.matches_local(&taiko));
    }

    #[test]
    fn ranges_and_length_behave() {
        let mut query = filters();
        query.mode = ModeFilter::Any;
        query.stars.enabled = true;
        query.stars.min = 5.0;
        query.stars.max = 7.0;
        query.ar.enabled = false;
        query.cs.enabled = false;
        query.length_min = "60".into();
        query.length_max = "not a number".into();

        let inside = LocalBeatmap {
            stars: Some(6.0),
            length_seconds: Some(120.0),
            ..Default::default()
        };
        assert!(query.matches_local(&inside));

        let too_easy = LocalBeatmap {
            stars: Some(4.9),
            length_seconds: Some(120.0),
            ..Default::default()
        };
        assert!(!query.matches_local(&too_easy));

        // Missing values never match an enabled numeric filter.
        let unknown = LocalBeatmap::default();
        assert!(!query.matches_local(&unknown));
    }

    #[test]
    fn normalize_widens_disabled_zero_ranges() {
        // `Default` (and older auto-add saves) store a disabled 0–0 range.
        let mut filters = BeatmapFilters::default();
        filters.normalize_ranges();
        assert_eq!((filters.stars.min, filters.stars.max), STARS_RANGE);
        assert!(!filters.stars.enabled);
        assert_eq!(filters, BeatmapFilters::with_full_ranges());

        let mut narrowed = RangeFilter {
            enabled: true,
            min: 7.0,
            max: 3.0,
        };
        narrowed.normalize(STARS_RANGE);
        assert_eq!((narrowed.min, narrowed.max), (7.0, 7.0));
        assert!(narrowed.enabled);
    }

    #[test]
    fn substring_match_near_end_does_not_overrun() {
        // The needle's first letter appearing within needle.len() of the
        // end used to slice past the haystack and panic.
        assert!(!ascii_contains_ignore_case("Atomosphere", "extra"));
        assert!(ascii_contains_ignore_case(
            "Atomosphere",
            "HERE".to_lowercase().as_str()
        ));
        assert!(ascii_contains_ignore_case("abc", "abc"));
        assert!(ascii_contains_ignore_case("abc", ""));
    }

    #[test]
    fn quick_search_matches_every_word_across_fields() {
        let mut query = filters();
        query.text = "camellia  EXTRA".into();
        let map = LocalBeatmap {
            artist: "Camellia".into(),
            title: "Exit This Earth's Atomosphere".into(),
            version: "Extra".into(),
            ..Default::default()
        };
        assert!(query.matches_local(&map));
        query.text = "camellia insane".into();
        assert!(!query.matches_local(&map));
        query.text = "   ".into();
        assert!(query.matches_local(&map));
        query.text = "camellia extra".into();
        assert_eq!(query.to_osu_search(), "camellia extra");
    }

    #[test]
    fn text_filters_match_case_insensitively() {
        // Enabled numeric filters hide maps with unknown values, so the
        // probe maps carry values inside the default full ranges.
        let mut query = filters();
        query.artist = "camellia".into();

        let map = LocalBeatmap {
            artist: "Camellia".into(),
            stars: Some(6.0),
            ar: Some(8.0),
            cs: Some(4.0),
            ..Default::default()
        };
        assert!(query.matches_local(&map));

        let map = LocalBeatmap {
            artist: "CAMELLIA".into(),
            stars: Some(6.0),
            ar: Some(8.0),
            cs: Some(4.0),
            ..Default::default()
        };
        assert!(query.matches_local(&map));

        let map = LocalBeatmap {
            artist: "kamex".into(),
            stars: Some(6.0),
            ar: Some(8.0),
            cs: Some(4.0),
            ..Default::default()
        };
        assert!(!query.matches_local(&map));
    }

    #[test]
    fn text_filters_stay_unicode_correct() {
        // Different scripts never fold into ASCII: no match, no crash.
        let mut query = filters();
        query.artist = "yuki".into();
        let map = LocalBeatmap {
            artist: "ユキ".into(),
            stars: Some(6.0),
            ar: Some(8.0),
            cs: Some(4.0),
            ..Default::default()
        };
        assert!(!query.matches_local(&map));

        // Non-ASCII needles and haystacks take the full Unicode path, so
        // their folds keep their real semantics (no ASCII-only shortcut).
        assert!(contains_lowered("CAFÉ", "café"));
        // Accents are preserved by folding: an ASCII needle never matches
        // an accented haystack.
        assert!(!contains_lowered("CAFÉ", "cafe"));
        // Sharp s stays sharp under lowercase folding: neither direction
        // matches the ASCII spelling.
        assert!(!contains_lowered("STRASSE", "straße"));
        assert!(!contains_lowered("Straße", "strasse"));
        // İ folds to i + combining dot, so plain "i" does not match it.
        assert!(!contains_lowered("İstanbul", "istanbul"));
    }

    #[test]
    fn ascii_search_matches_beside_non_ascii_text() {
        // The needle appears verbatim beside non-ASCII neighbours: the
        // byte-level search must find it inside mixed-content haystacks.
        assert!(contains_lowered("DJ Strawberry ❄ remix", "strawberry"));
        assert!(contains_lowered("Strawberry ❄ Shortcake", "SHORTCAKE"));
        assert!(!contains_lowered("DJ ❄ remix", "strawberry"));
    }
}
