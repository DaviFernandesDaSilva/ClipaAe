//! SQLite clip library index, FFmpeg metadata/thumbnail/waveform extraction, and search/filter queries.
use std::collections::HashSet;
use encore_common::platform::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use encore_common::diagnostics::{parse_ffmpeg_clip_audio, AudioClipMetadata};
use encore_common::Config;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

const WAVEFORM_BUCKETS: usize = 240;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipRecord {
    pub id: String,
    pub path: String,
    pub title: String,
    pub game: String,
    pub tag: String,
    pub description: String,
    pub favorite: bool,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub audio_tracks: u32,
    pub size_bytes: u64,
    pub created_at: i64,
    pub thumb_path: String,
    /// False until the user has had the clip in front of them (opened,
    /// clicked, or the new-clip notice expired); drives the "new" badge.
    pub seen: bool,
    /// Audio routing persisted in the clip file (track roles/sources).
    /// `None` for clips saved before the metadata existed: the editor
    /// keeps the historical Game/Chat/Microphone labels for those.
    pub audio_meta: Option<AudioClipMetadata>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortOrder {
    Newest,
    Oldest,
    Longest,
    FavoritesFirst,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClipQuery {
    pub search: String,
    pub game: Option<String>,
    pub favorites_only: bool,
    pub sort: Option<SortOrder>,
}

pub struct ClipStore {
    conn: Connection,
    thumbs_dir: PathBuf,
    waveforms_dir: PathBuf,
}

/// Clip ids are 16 lowercase hex digits ([`stable_id`]). Anything
/// else arriving from the UI must never reach a filesystem path:
/// `../` segments in an id would otherwise read, write or delete
/// `.json` files outside the waveforms cache.
fn validate_clip_id(id: &str) -> Result<(), String> {
    if id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err("Invalid clip id".into())
    }
}

fn stable_id(path: &Path) -> String {
    // Preserve legacy case-insensitive IDs on Windows and distinct Unix filenames.
    #[cfg(windows)]
    let s = path.to_string_lossy().to_lowercase();
    #[cfg(not(windows))]
    let s = path.to_string_lossy();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[derive(Debug)]
struct ProbedMedia {
    duration_ms: u64,
    width: u32,
    height: u32,
    fps: f64,
    audio_tracks: u32,
    game: Option<String>,
    audio_meta: Option<AudioClipMetadata>,
}

fn parse_duration_ms(line: &str) -> Option<u64> {
    let idx = line.find("Duration:")?;
    let rest = line[idx + 9..].trim_start();
    let ts = rest.split(',').next()?.trim();
    let mut parts = ts.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    Some(((h * 3600.0 + m * 60.0 + s) * 1000.0).round() as u64)
}

fn parse_video_dims_fps(line: &str) -> (u32, u32, f64) {
    let mut width = 0u32;
    let mut height = 0u32;
    let mut fps = 60.0f64;
    for tok in line.split(|c: char| c == ',' || c.is_whitespace()) {
        if let Some((a, b)) = tok.split_once('x') {
            if let (Ok(w), Ok(h)) = (a.parse::<u32>(), b.parse::<u32>()) {
                if w >= 64 && h >= 64 {
                    width = w;
                    height = h;
                }
            }
        }
    }
    if let Some(pos) = line.find(" fps") {
        let before = line[..pos].trim();
        if let Some(num) = before.split(|c: char| c == ',' || c.is_whitespace()).next_back() {
            if let Ok(v) = num.parse::<f64>() {
                if v > 0.0 {
                    fps = v;
                }
            }
        }
    }
    (width, height, fps)
}

fn probe_media(ffmpeg: &Path, path: &Path) -> ProbedMedia {
    let out = Command::new(ffmpeg)
        .background()
        .args(["-hide_banner", "-i"])
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();

    let mut probed = ProbedMedia {
        duration_ms: 0,
        width: 0,
        height: 0,
        fps: 60.0,
        audio_tracks: 0,
        game: None,
        audio_meta: None,
    };

    let Ok(out) = out else { return probed };
    let text = String::from_utf8_lossy(&out.stderr);
    let mut parsed_audio = parse_ffmpeg_clip_audio(&text);
    // `ffmpeg -i` truncates metadata values at 256 chars, cutting
    // the routing JSON; ffmetadata prints it whole.
    if let Ok(meta_out) = Command::new(ffmpeg)
        .background()
        .args(["-hide_banner", "-i"])
        .arg(path)
        .args(["-f", "ffmetadata", "-"])
        .output()
    {
        if let Some(metadata) =
            encore_common::diagnostics::parse_ffmetadata(&String::from_utf8_lossy(&meta_out.stdout))
        {
            parsed_audio.metadata = Some(metadata);
        }
    }
    probed.audio_meta = parsed_audio.effective_metadata();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Duration:") {
            if let Some(ms) = parse_duration_ms(trimmed) {
                probed.duration_ms = ms;
            }
        } else if trimmed.contains("Video:") {
            let (w, h, fps) = parse_video_dims_fps(trimmed);
            probed.width = w;
            probed.height = h;
            probed.fps = fps;
        } else if trimmed.contains("Audio:") {
            probed.audio_tracks += 1;
        } else if let Some(pos) = trimmed.find("encore_game:") {
            let g = trimmed[pos + 12..].trim();
            if !g.is_empty() {
                probed.game = Some(g.to_string());
            }
        }
    }
    probed
}

fn parse_audio_meta(text: &str) -> Option<AudioClipMetadata> {
    if text.trim().is_empty() {
        None
    } else {
        AudioClipMetadata::from_metadata_value(text)
    }
}

fn infer_game_name(path: &Path, probed_game: Option<String>) -> String {
    if let Some(g) = probed_game {
        return g;
    }
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    for (needle, label) in [
        ("valorant", "VALORANT"),
        ("league", "League of Legends"),
        ("cs2", "Counter-Strike 2"),
        ("fortnite", "Fortnite"),
        ("apex", "Apex Legends"),
        ("overwatch", "Overwatch"),
        ("rocket", "Rocket League"),
        ("gta", "GTA V"),
    ] {
        if name.contains(needle) {
            return label.to_string();
        }
    }
    "Desktop Clip Capture".to_string()
}

fn default_title(path: &Path, game: &str) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Clip");
    if game != "Desktop Clip Capture" {
        format!("{game} — {stem}")
    } else {
        stem.to_string()
    }
}

fn generate_thumbnail(ffmpeg: &Path, src: &Path, thumb: &Path, duration_ms: u64) -> bool {
    if let Some(parent) = thumb.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let seek_secs = if duration_ms > 3000 { 1.0 } else { (duration_ms as f64 / 3000.0).max(0.0) };
    let seek_str = format!("{seek_secs:.2}");
    let status = Command::new(ffmpeg)
        .background()
        .args(["-y", "-ss", &seek_str, "-i"])
        .arg(src)
        .args(["-vframes", "1", "-vf", "scale=480:-2", "-q:v", "4"])
        .arg(thumb)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    status.is_ok_and(|s| s.success()) && thumb.exists()
}

impl ClipStore {
    pub fn open_default() -> Result<Self, String> {
        let dir = Config::dir();
        let db = dir.join("clipaae.db");
        // ClipaAe began as a fork of Encore: adopt its library database.
        let legacy = dir.join("encore.db");
        if !db.exists() && legacy.exists() {
            let _ = std::fs::rename(&legacy, &db);
            for suffix in ["-wal", "-shm"] {
                let from = dir.join(format!("encore.db{suffix}"));
                if from.exists() {
                    let _ = std::fs::rename(from, dir.join(format!("clipaae.db{suffix}")));
                }
            }
        }
        Self::open_at(&db, &dir.join("thumbs"), &dir.join("waveforms"))
    }

    /// Open the SQLite file, quarantining a corrupt one instead of
    /// failing forever: the library UI treats an open error as fatal
    /// at startup, so a damaged database (power loss mid-write, disk
    /// error) would lock the user out of the app with no recovery
    /// path. The corrupt file is renamed aside untouched, never
    /// deleted, and a fresh database takes its place. Errors that
    /// are not corruption (locked, permission) still propagate.
    fn open_connection(db_path: &Path) -> Result<Connection, String> {
        let conn = Connection::open(db_path).map_err(|e| e.to_string())?;
        let check: Result<String, _> =
            conn.query_row("PRAGMA quick_check", [], |r| r.get(0));
        let corrupt = match &check {
            Ok(result) => result != "ok",
            Err(e) => {
                let msg = e.to_string().to_lowercase();
                msg.contains("not a database") || msg.contains("malformed") || msg.contains("corrupt")
            }
        };
        if !corrupt {
            return match check {
                Ok(_) => Ok(conn),
                Err(e) => Err(e.to_string()),
            };
        }
        drop(conn);
        let stamp = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        for suffix in ["", "-wal", "-shm"] {
            let from = PathBuf::from(format!("{}{suffix}", db_path.display()));
            if from.exists() {
                let to = PathBuf::from(format!("{}.corrupt-{stamp}{suffix}", db_path.display()));
                std::fs::rename(&from, &to).map_err(|e| {
                    format!("The clip database is corrupt and could not be set aside: {e}")
                })?;
            }
        }
        eprintln!(
            "ClipaAe: corrupt clip database set aside as {}.corrupt-{stamp}; starting a fresh library index",
            db_path.display()
        );
        Connection::open(db_path).map_err(|e| e.to_string())
    }

    pub fn open_at(db_path: &Path, thumbs_dir: &Path, waveforms_dir: &Path) -> Result<Self, String> {
        if let Some(p) = db_path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::create_dir_all(thumbs_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(waveforms_dir).map_err(|e| e.to_string())?;

        let conn = Self::open_connection(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS clips (
                id TEXT PRIMARY KEY,
                path TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL,
                game TEXT NOT NULL,
                tag TEXT NOT NULL DEFAULT '',
                description TEXT NOT NULL DEFAULT '',
                favorite INTEGER NOT NULL DEFAULT 0,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                width INTEGER NOT NULL DEFAULT 0,
                height INTEGER NOT NULL DEFAULT 0,
                fps REAL NOT NULL DEFAULT 60.0,
                audio_tracks INTEGER NOT NULL DEFAULT 1,
                size_bytes INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                thumb_path TEXT NOT NULL DEFAULT ''
            );",
        )
        .map_err(|e| e.to_string())?;
        // seen_at arrived after the first schema: add it once and treat
        // everything already indexed as seen, so only future clips badge.
        let has_seen_at: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('clips') WHERE name = 'seen_at'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        if !has_seen_at {
            conn.execute_batch(
                "ALTER TABLE clips ADD COLUMN seen_at INTEGER;
                 UPDATE clips SET seen_at = created_at;",
            )
            .map_err(|e| e.to_string())?;
        }
        // audio_meta (the clip's persisted audio routing, as JSON)
        // arrived with the 0.1.12 diagnostics work. Existing rows keep
        // the empty default: their files predate the metadata, and
        // absence means the historical track labels.
        let has_audio_meta: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('clips') WHERE name = 'audio_meta'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        if !has_audio_meta {
            conn.execute_batch("ALTER TABLE clips ADD COLUMN audio_meta TEXT NOT NULL DEFAULT '';")
                .map_err(|e| e.to_string())?;
        }
        Ok(Self {
            conn,
            thumbs_dir: thumbs_dir.to_path_buf(),
            waveforms_dir: waveforms_dir.to_path_buf(),
        })
    }

    /// A clip whose file moved (e.g. the clips folder was renamed) keeps its
    /// row — title, tag, favourite — under the new path-derived id. Matching
    /// is by file name against files not already claimed by another row.
    fn rekey_moved_files(&self, files: &[PathBuf], disk_ids: &HashSet<String>) -> Result<(), String> {
        let mut stmt = self.conn.prepare("SELECT id, path FROM clips").map_err(|e| e.to_string())?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        drop(stmt);
        let row_ids: HashSet<&str> = rows.iter().map(|(id, _)| id.as_str()).collect();
        for (old_id, old_path) in &rows {
            if disk_ids.contains(old_id) {
                continue;
            }
            let Some(file_name) = Path::new(old_path).file_name() else { continue };
            let Some(new_path) = files.iter().find(|f| {
                f.file_name() == Some(file_name) && !row_ids.contains(stable_id(f).as_str())
            }) else { continue };
            let new_id = stable_id(new_path);
            let new_thumb = self.thumbs_dir.join(format!("{new_id}.jpg"));
            let _ = std::fs::rename(self.thumbs_dir.join(format!("{old_id}.jpg")), &new_thumb);
            let _ = std::fs::rename(
                self.waveforms_dir.join(format!("{old_id}.json")),
                self.waveforms_dir.join(format!("{new_id}.json")),
            );
            self.conn
                .execute(
                    "UPDATE clips SET id = ?1, path = ?2, thumb_path = ?3 WHERE id = ?4",
                    params![
                        &new_id,
                        new_path.to_string_lossy().as_ref(),
                        new_thumb.to_string_lossy().as_ref(),
                        old_id,
                    ],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Scan `clips_dir`, prune deleted files, and index/thumbnail any new or changed `.mp4` files.
    pub fn sync_dir(&self, clips_dir: &Path, ffmpeg: &Path) -> Result<(), String> {
        // An unreadable clips folder (removed drive, revoked permission)
        // must never look like an empty one: pruning on a failed scan
        // would wipe the whole index (favorites, titles, tags) and the
        // library would silently come back empty. Fail loudly and keep
        // every row until the folder can be read again.
        std::fs::create_dir_all(clips_dir).map_err(|e| {
            format!(
                "Não consegui acessar a pasta de clips ({}): {e}. Confere se o drive está conectado ou troca a pasta nas Configurações.",
                clips_dir.display()
            )
        })?;
        let rd = std::fs::read_dir(clips_dir).map_err(|e| {
            format!(
                "Não consegui ler a pasta de clips ({}): {e}. Confere se o drive está conectado ou troca a pasta nas Configurações.",
                clips_dir.display()
            )
        })?;
        let mut disk_ids = HashSet::new();
        let mut files = Vec::new();
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
                let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if fname.ends_with(".joined.mp4") || fname.starts_with(".tmp_") {
                    continue;
                }
                files.push(p);
            }
        }

        for path in &files {
            disk_ids.insert(stable_id(path));
        }
        self.rekey_moved_files(&files, &disk_ids)?;

        for path in &files {
            let id = stable_id(path);
            // One file vanishing between the scan and this stat (deleted
            // or moved outside ClipaAe) must not fail the whole library:
            // skip it this round and keep its row (its id is already in
            // `disk_ids`, so the prune below leaves it alone).
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            let size_bytes = meta.len();
            if size_bytes < 1024 {
                continue; // skip incomplete/empty files
            }
            let created_at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            let existing: Option<(u64, String)> = self
                .conn
                .query_row(
                    "SELECT size_bytes, thumb_path FROM clips WHERE id = ?1",
                    params![&id],
                    |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?)),
                )
                .ok();

            let needs_probe = match existing {
                Some((prev_size, prev_thumb)) => {
                    prev_size != size_bytes || prev_thumb.is_empty() || !Path::new(&prev_thumb).exists()
                }
                None => true,
            };

            if needs_probe {
                let probed = probe_media(ffmpeg, path);
                let game = infer_game_name(path, probed.game);
                let title = default_title(path, &game);
                let thumb = self.thumbs_dir.join(format!("{id}.jpg"));
                let thumb_str = if generate_thumbnail(ffmpeg, path, &thumb, probed.duration_ms) {
                    thumb.to_string_lossy().into_owned()
                } else {
                    String::new()
                };
                let audio_meta = probed
                    .audio_meta
                    .as_ref()
                    .map(|meta| meta.to_metadata_value())
                    .unwrap_or_default();
                self.conn
                    .execute(
                        "INSERT INTO clips (id, path, title, game, duration_ms, width, height, fps, audio_tracks, size_bytes, created_at, thumb_path, audio_meta)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                         ON CONFLICT(id) DO UPDATE SET
                           duration_ms = excluded.duration_ms,
                           width = excluded.width,
                           height = excluded.height,
                           fps = excluded.fps,
                           audio_tracks = excluded.audio_tracks,
                           size_bytes = excluded.size_bytes,
                           thumb_path = excluded.thumb_path,
                           audio_meta = excluded.audio_meta",
                        params![
                            &id,
                            path.to_string_lossy().as_ref(),
                            &title,
                            &game,
                            probed.duration_ms as i64,
                            probed.width as i64,
                            probed.height as i64,
                            probed.fps,
                            probed.audio_tracks.max(1) as i64,
                            size_bytes as i64,
                            created_at,
                            &thumb_str,
                            &audio_meta,
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }

        // Prune DB rows whose files were removed outside ClipaAe.
        let mut stmt = self.conn.prepare("SELECT id, path FROM clips").map_err(|e| e.to_string())?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        drop(stmt);
        for (id, p) in rows {
            if !disk_ids.contains(&id) || !Path::new(&p).exists() {
                let _ = self.conn.execute("DELETE FROM clips WHERE id = ?1", params![&id]);
                let _ = std::fs::remove_file(self.thumbs_dir.join(format!("{id}.jpg")));
                let _ = std::fs::remove_file(self.waveforms_dir.join(format!("{id}.json")));
                self.remove_track_caches(&id);
            }
        }
        Ok(())
    }

    pub fn list(&self, q: &ClipQuery) -> Result<Vec<ClipRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, path, title, game, tag, description, favorite, duration_ms, width, height, fps, audio_tracks, size_bytes, created_at, thumb_path, seen_at, audio_meta
                 FROM clips",
            )
            .map_err(|e| e.to_string())?;
        let mut items: Vec<ClipRecord> = stmt
            .query_map([], |r| {
                Ok(ClipRecord {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    title: r.get(2)?,
                    game: r.get(3)?,
                    tag: r.get(4)?,
                    description: r.get(5)?,
                    favorite: r.get::<_, i64>(6)? != 0,
                    duration_ms: r.get::<_, i64>(7)? as u64,
                    width: r.get::<_, i64>(8)? as u32,
                    height: r.get::<_, i64>(9)? as u32,
                    fps: r.get(10)?,
                    audio_tracks: r.get::<_, i64>(11)? as u32,
                    size_bytes: r.get::<_, i64>(12)? as u64,
                    created_at: r.get(13)?,
                    thumb_path: r.get(14)?,
                    seen: r.get::<_, Option<i64>>(15)?.is_some(),
                    audio_meta: parse_audio_meta(&r.get::<_, String>(16)?),
                })
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();

        let search = q.search.trim().to_lowercase();
        items.retain(|c| {
            if q.favorites_only && !c.favorite {
                return false;
            }
            if let Some(ref g) = q.game {
                if !g.is_empty() && !g.eq_ignore_ascii_case("all") && !c.game.eq_ignore_ascii_case(g) {
                    return false;
                }
            }
            if !search.is_empty() {
                let hay = format!("{} {} {} {}", c.title, c.game, c.tag, c.description).to_lowercase();
                if !hay.contains(&search) {
                    return false;
                }
            }
            true
        });

        match q.sort.unwrap_or(SortOrder::Newest) {
            SortOrder::Newest => items.sort_by_key(|b| std::cmp::Reverse(b.created_at)),
            SortOrder::Oldest => items.sort_by_key(|a| a.created_at),
            SortOrder::Longest => items.sort_by_key(|b| std::cmp::Reverse(b.duration_ms)),
            SortOrder::FavoritesFirst => {
                items.sort_by_key(|b| std::cmp::Reverse((b.favorite, b.created_at)))
            }
        }
        Ok(items)
    }

    pub fn get(&self, id: &str) -> Result<ClipRecord, String> {
        self.conn
            .query_row(
                "SELECT id, path, title, game, tag, description, favorite, duration_ms, width, height, fps, audio_tracks, size_bytes, created_at, thumb_path, seen_at, audio_meta
                 FROM clips WHERE id = ?1",
                params![id],
                |r| {
                    Ok(ClipRecord {
                        id: r.get(0)?,
                        path: r.get(1)?,
                        title: r.get(2)?,
                        game: r.get(3)?,
                        tag: r.get(4)?,
                        description: r.get(5)?,
                        favorite: r.get::<_, i64>(6)? != 0,
                        duration_ms: r.get::<_, i64>(7)? as u64,
                        width: r.get::<_, i64>(8)? as u32,
                        height: r.get::<_, i64>(9)? as u32,
                        fps: r.get(10)?,
                        audio_tracks: r.get::<_, i64>(11)? as u32,
                        size_bytes: r.get::<_, i64>(12)? as u64,
                        created_at: r.get(13)?,
                        thumb_path: r.get(14)?,
                        seen: r.get::<_, Option<i64>>(15)?.is_some(),
                        audio_meta: parse_audio_meta(&r.get::<_, String>(16)?),
                    })
                },
            )
            .map_err(|e| e.to_string())
    }

    pub fn set_seen(&self, id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE clips SET seen_at = CAST(strftime('%s','now') AS INTEGER) WHERE id = ?1 AND seen_at IS NULL",
                params![id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn mark_all_seen(&self) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE clips SET seen_at = CAST(strftime('%s','now') AS INTEGER) WHERE seen_at IS NULL",
                [],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_favorite(&self, id: &str, fav: bool) -> Result<(), String> {
        self.conn
            .execute("UPDATE clips SET favorite = ?1 WHERE id = ?2", params![fav as i64, id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn update_details(&self, id: &str, title: &str, tag: &str, description: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE clips SET title = ?1, tag = ?2, description = ?3 WHERE id = ?4",
                params![title, tag, description, id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Per-track `.m4a` previews extracted for the editor live next to
    /// the waveform cache; they belong to the clip and go with it.
    fn remove_track_caches(&self, id: &str) {
        for track in 0..3 {
            let _ = std::fs::remove_file(self.waveforms_dir.join(format!("{id}_t{track}.m4a")));
        }
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        validate_clip_id(id)?;
        if let Ok(rec) = self.get(id) {
            // A clip file that cannot be removed (open in another
            // program, permission) must fail the delete loudly: dropping
            // only the row would resurrect the clip on the next sync
            // while the UI already said "deleted".
            match std::fs::remove_file(&rec.path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(format!(
                        "Não consegui apagar o arquivo do clip ({}): {e}. Ele pode estar aberto em outro programa — fecha ele e tenta de novo.",
                        rec.path
                    ));
                }
            }
            if !rec.thumb_path.is_empty() {
                let _ = std::fs::remove_file(&rec.thumb_path);
            }
        }
        let _ = std::fs::remove_file(self.waveforms_dir.join(format!("{id}.json")));
        self.remove_track_caches(id);
        self.conn
            .execute("DELETE FROM clips WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Extract normalized peak amplitudes (`[0.0..1.0]`, 240 buckets) per audio track, cached on disk.
    pub fn get_waveforms(&self, id: &str, ffmpeg: &Path) -> Result<Vec<Vec<f32>>, String> {
        validate_clip_id(id)?;
        let cache = self.waveforms_dir.join(format!("{id}.json"));
        if let Ok(raw) = std::fs::read_to_string(&cache) {
            if let Ok(parsed) = serde_json::from_str::<Vec<Vec<f32>>>(&raw) {
                return Ok(parsed);
            }
        }
        let rec = self.get(id)?;
        let count = rec.audio_tracks.clamp(1, 3);
        let mut tracks = Vec::with_capacity(count as usize);
        for t in 0..count {
            tracks.push(extract_track_peaks(ffmpeg, Path::new(&rec.path), t, rec.duration_ms));
        }
        let _ = std::fs::write(&cache, serde_json::to_string(&tracks).unwrap_or_default());
        Ok(tracks)
    }
}

/// Samples per second of the mono PCM FFmpeg emits for peak extraction.
const WAVEFORM_SAMPLE_RATE: u64 = 16_000;
/// Fallback block size (samples) when the clip duration is unknown: peaks are
/// kept per block and folded into buckets at the end, so memory stays bounded
/// (4 bytes per 64 ms of audio) instead of holding the whole track.
const WAVEFORM_FALLBACK_BLOCK: u64 = 1024;

/// Reduce a stream of little-endian S16 mono samples to `WAVEFORM_BUCKETS`
/// normalized peaks without holding the track in memory. `total_samples` is
/// the expected sample count (from the probed duration); bucket boundaries
/// follow it, so a few milliseconds of container/priming error shift a
/// boundary by far less than one bucket. With `total_samples == 0` the
/// stream is folded from per-block peaks instead.
fn peaks_from_reader<R: std::io::Read>(mut reader: R, total_samples: u64) -> Vec<f32> {
    let mut peaks = vec![0.0f32; WAVEFORM_BUCKETS];
    let mut blocks: Vec<f32> = Vec::new();
    let mut buf = [0u8; 32 * 1024];
    let mut carry: Option<u8> = None;
    let mut index: u64 = 0;
    let mut block_max: u32 = 0;
    let mut seen_any = false;
    loop {
        let read = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        let mut bytes: &[u8] = &buf[..read];
        if let Some(first) = carry.take() {
            if bytes.is_empty() {
                carry = Some(first);
                continue;
            }
            let sample = i16::from_le_bytes([first, bytes[0]]);
            record_sample(sample, &mut index, total_samples, &mut peaks, &mut blocks, &mut block_max);
            seen_any = true;
            bytes = &bytes[1..];
        }
        let mut chunks = bytes.chunks_exact(2);
        for pair in &mut chunks {
            let sample = i16::from_le_bytes([pair[0], pair[1]]);
            record_sample(sample, &mut index, total_samples, &mut peaks, &mut blocks, &mut block_max);
            seen_any = true;
        }
        if let Some(&last) = chunks.remainder().first() {
            carry = Some(last);
        }
    }
    if !seen_any {
        return vec![0.0; WAVEFORM_BUCKETS];
    }
    if total_samples == 0 {
        if index % WAVEFORM_FALLBACK_BLOCK != 0 {
            blocks.push((block_max as f32 / 32768.0).min(1.0));
        }
        if blocks.is_empty() {
            return vec![0.0; WAVEFORM_BUCKETS];
        }
        for (i, peak) in blocks.iter().enumerate() {
            let bucket = (i * WAVEFORM_BUCKETS) / blocks.len();
            if *peak > peaks[bucket] {
                peaks[bucket] = *peak;
            }
        }
    }
    peaks
}

fn record_sample(
    sample: i16,
    index: &mut u64,
    total_samples: u64,
    peaks: &mut [f32],
    blocks: &mut Vec<f32>,
    block_max: &mut u32,
) {
    let amp = (sample as i32).unsigned_abs();
    if total_samples > 0 {
        let bucket = ((*index * WAVEFORM_BUCKETS as u64) / total_samples).min(WAVEFORM_BUCKETS as u64 - 1) as usize;
        let value = (amp as f32 / 32768.0).min(1.0);
        if value > peaks[bucket] {
            peaks[bucket] = value;
        }
    } else {
        *block_max = (*block_max).max(amp);
        if (*index + 1) % WAVEFORM_FALLBACK_BLOCK == 0 {
            blocks.push((*block_max as f32 / 32768.0).min(1.0));
            *block_max = 0;
        }
    }
    *index += 1;
}

fn extract_track_peaks(ffmpeg: &Path, src: &Path, track_idx: u32, duration_ms: u64) -> Vec<f32> {
    let map = format!("0:a:{track_idx}");
    let child = Command::new(ffmpeg)
        .background()
        .args(["-i"])
        .arg(src)
        .args(["-map", &map, "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return vec![0.0; WAVEFORM_BUCKETS] };
    let Some(stdout) = child.stdout.take() else { return vec![0.0; WAVEFORM_BUCKETS] };
    // Stream the PCM: a screen recording can run for hours, and buffering the
    // whole track (twice: bytes, then samples) cost ~225 MiB per hour.
    let total_samples = duration_ms * WAVEFORM_SAMPLE_RATE / 1000;
    let peaks = peaks_from_reader(std::io::BufReader::new(stdout), total_samples);
    match child.wait() {
        Ok(status) if status.success() => peaks,
        _ => vec![0.0; WAVEFORM_BUCKETS],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reader that yields at most `chunk` bytes per read, to exercise the
    /// odd-byte carry across chunk boundaries.
    struct Throttled<'a> {
        data: &'a [u8],
        chunk: usize,
    }
    impl std::io::Read for Throttled<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.chunk.min(buf.len()).min(self.data.len());
            buf[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    fn synthetic_pcm(samples: usize) -> Vec<u8> {
        // Deterministic pseudo-random S16 samples with a known loud spike.
        let mut state: u32 = 0x1234_5678;
        let mut out = Vec::with_capacity(samples * 2);
        for i in 0..samples {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let mut v = ((state >> 16) % 20_000) as i16 - 10_000;
            if i == samples / 3 {
                v = 32_767;
            }
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    /// The pre-streaming algorithm, kept as the parity reference.
    fn reference_peaks(pcm: &[u8]) -> Vec<f32> {
        let samples: Vec<i16> = pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let total = samples.len();
        let mut peaks = Vec::with_capacity(WAVEFORM_BUCKETS);
        for b in 0..WAVEFORM_BUCKETS {
            let start = (b * total) / WAVEFORM_BUCKETS;
            let end = (((b + 1) * total) / WAVEFORM_BUCKETS).max(start + 1).min(total);
            let max_amp = samples[start..end].iter().map(|&s| (s as i32).unsigned_abs()).max().unwrap_or(0);
            peaks.push((max_amp as f32 / 32768.0).min(1.0));
        }
        peaks
    }

    #[test]
    fn streaming_peaks_match_buffered_algorithm() {
        // 48000 samples = 3 s at 16 kHz; divisible by 240, so the streaming
        // partition and the buffered partition coincide exactly.
        let pcm = synthetic_pcm(48_000);
        let expected = reference_peaks(&pcm);
        for chunk in [1usize, 3, 7, 1024, 65_536] {
            let got = peaks_from_reader(Throttled { data: &pcm, chunk }, 48_000);
            assert_eq!(got, expected, "chunk size {chunk}");
        }
        // The loud spike at sample 16000 lands in bucket 80 at full scale.
        assert_eq!(expected[80], 32767.0 / 32768.0);
    }

    #[test]
    fn streaming_peaks_without_known_duration_fold_blocks() {
        let pcm = synthetic_pcm(48_000);
        let got = peaks_from_reader(Throttled { data: &pcm, chunk: 4096 }, 0);
        assert_eq!(got.len(), WAVEFORM_BUCKETS);
        // Block folding preserves the global peak and keeps every bucket sane.
        let reference = reference_peaks(&pcm);
        let global = |v: &[f32]| v.iter().copied().fold(0.0f32, f32::max);
        assert_eq!(global(&got), global(&reference));
        assert!(got.iter().all(|p| (0.0..=1.0).contains(p)));
    }

    #[test]
    fn streaming_peaks_handle_empty_and_short_streams() {
        assert_eq!(peaks_from_reader(Throttled { data: &[], chunk: 4 }, 1000), vec![0.0; WAVEFORM_BUCKETS]);
        assert_eq!(peaks_from_reader(Throttled { data: &[0x00], chunk: 4 }, 1000), vec![0.0; WAVEFORM_BUCKETS]);
        let one = 16_384i16.to_le_bytes();
        let got = peaks_from_reader(Throttled { data: &one, chunk: 1 }, 48_000);
        assert_eq!(got[0], 0.5);
        assert!(got[1..].iter().all(|p| *p == 0.0));
    }

    #[test]
    fn clip_ids_follow_platform_filename_case_rules() {
        let upper = stable_id(Path::new("Clips/Replay.mp4"));
        let lower = stable_id(Path::new("Clips/replay.mp4"));
        if cfg!(windows) {
            assert_eq!(upper, lower, "Windows IDs must remain compatible with existing libraries");
        } else {
            assert_ne!(upper, lower, "Distinct Unix filenames must not overwrite each other");
        }
    }

    fn test_ffmpeg() -> PathBuf {
        let ff = encore_common::ffmpeg_path();
        assert!(Command::new(&ff).arg("-version").output().is_ok(), "FFmpeg is required for media tests");
        ff
    }

    #[test]
    fn unreadable_clips_folder_fails_loudly_without_pruning_the_index() {
        let dir = std::env::temp_dir().join(format!("encore_store_unreadable_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ClipStore::open_at(&dir.join("clipaae.db"), &dir.join("thumbs"), &dir.join("waveforms")).unwrap();
        // One indexed clip whose file lives on the "removed drive".
        let clip_path = dir.join("drive").join("ClipaAe_keep.mp4");
        let id = stable_id(&clip_path);
        store
            .conn
            .execute(
                "INSERT INTO clips (id, path, title, game, duration_ms, width, height, fps, audio_tracks, size_bytes, created_at, thumb_path, audio_meta)
                 VALUES (?1, ?2, 'Keep me', 'VALORANT', 60000, 1920, 1080, 60.0, 3, 1000000, 1, '', '')",
                params![&id, clip_path.to_string_lossy().as_ref()],
            )
            .unwrap();

        // A regular file where the folder should be: create/read both fail.
        let blocker = dir.join("not-a-folder");
        std::fs::write(&blocker, b"file").unwrap();
        let err = store.sync_dir(&blocker.join("clips"), Path::new("ffmpeg")).unwrap_err();
        assert!(err.contains("pasta de clips"), "error names the folder problem: {err}");

        let items = store.list(&ClipQuery::default()).unwrap();
        assert_eq!(items.len(), 1, "an unreadable folder must not prune the index");
        assert_eq!(items[0].title, "Keep me");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_removes_track_caches_and_reports_unremovable_files() {
        let dir = std::env::temp_dir().join(format!("encore_store_delete_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let clips_dir = dir.join("clips");
        std::fs::create_dir_all(&clips_dir).unwrap();
        let store = ClipStore::open_at(&dir.join("clipaae.db"), &dir.join("thumbs"), &dir.join("waveforms")).unwrap();
        let clip_path = clips_dir.join("ClipaAe_del.mp4");
        std::fs::write(&clip_path, b"clip").unwrap();
        let id = stable_id(&clip_path);
        store
            .conn
            .execute(
                "INSERT INTO clips (id, path, title, game, duration_ms, width, height, fps, audio_tracks, size_bytes, created_at, thumb_path, audio_meta)
                 VALUES (?1, ?2, 'Delete me', 'VALORANT', 1000, 640, 360, 60.0, 3, 4, 1, '', '')",
                params![&id, clip_path.to_string_lossy().as_ref()],
            )
            .unwrap();
        let cache = dir.join("waveforms").join(format!("{id}_t1.m4a"));
        std::fs::write(&cache, b"audio").unwrap();

        store.delete(&id).unwrap();
        assert!(!clip_path.exists());
        assert!(!cache.exists(), "track cache goes with the clip");
        assert!(store.list(&ClipQuery::default()).unwrap().is_empty());

        // A clip file that cannot be removed (a directory squatting on
        // the path stands in for a locked file) fails the delete and
        // keeps the row, instead of reporting success and resurrecting
        // the clip on the next sync.
        let locked_path = clips_dir.join("ClipaAe_locked.mp4");
        std::fs::create_dir_all(&locked_path).unwrap();
        let locked_id = stable_id(&locked_path);
        store
            .conn
            .execute(
                "INSERT INTO clips (id, path, title, game, duration_ms, width, height, fps, audio_tracks, size_bytes, created_at, thumb_path, audio_meta)
                 VALUES (?1, ?2, 'Locked', 'VALORANT', 1000, 640, 360, 60.0, 3, 4, 1, '', '')",
                params![&locked_id, locked_path.to_string_lossy().as_ref()],
            )
            .unwrap();
        let err = store.delete(&locked_id).unwrap_err();
        assert!(err.contains("apagar o arquivo"), "delete names the failure: {err}");
        assert_eq!(store.list(&ClipQuery::default()).unwrap().len(), 1, "row survives a failed delete");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn indexes_clip_generates_thumb_waveforms_and_persists_details() {
        let ff = test_ffmpeg();
        let dir = std::env::temp_dir().join(format!("encore_store_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let clips_dir = dir.join("clips");
        std::fs::create_dir_all(&clips_dir).unwrap();
        let clip_path = clips_dir.join("ClipaAe_test_clip.mp4");

        // Create a 2-second 3-track synthetic MP4 using FFmpeg lavfi,
        // with the audio routing metadata a monitor capture writes.
        let audio_meta = encore_common::diagnostics::AudioClipMetadata {
            v: 1,
            target: "monitor".into(),
            audio_mode: "Applications".into(),
            chat_off_fullscreen: Some(true),
            chat_off_source: "base".into(),
            primary_contains_chat: false,
            chat_containment: "unknown".into(),
            known_game_source: "none".into(),
            tracks: vec![
                encore_common::diagnostics::ClipTrackMetadata {
                    i: 0,
                    role: "system".into(),
                    source_kind: "loopback_device".into(),
                    source: "default".into(),
                    suppressed: false,
                    reason: None,
                },
                encore_common::diagnostics::ClipTrackMetadata {
                    i: 1,
                    role: "chat".into(),
                    source_kind: "none".into(),
                    source: String::new(),
                    suppressed: true,
                    reason: Some("chat_off_fullscreen_monitor".into()),
                },
                encore_common::diagnostics::ClipTrackMetadata {
                    i: 2,
                    role: "microphone".into(),
                    source_kind: "capture_device".into(),
                    source: "default".into(),
                    suppressed: false,
                    reason: None,
                },
            ],
        };
        let audio_meta_arg = format!(
            "{}={}",
            encore_common::diagnostics::CLIP_AUDIO_METADATA_KEY,
            audio_meta.to_metadata_value()
        );
        let st = Command::new(&ff)
            .args([
                "-y",
                "-f", "lavfi", "-i", "color=c=teal:s=640x360:r=30:d=2",
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=2",
                "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo:d=2",
                "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000:duration=2",
                "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a",
                "-c:v", "libx264", "-c:a", "aac",
                "-metadata", "comment=encore_game:VALORANT",
                "-metadata", &audio_meta_arg,
                "-metadata:s:a:0", "title=System",
                "-metadata:s:a:1", "title=Chat",
                "-metadata:s:a:2", "title=Microphone",
                "-movflags", "+faststart+use_metadata_tags",
            ])
            .arg(&clip_path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success());

        let store = ClipStore::open_at(&dir.join("clipaae.db"), &dir.join("thumbs"), &dir.join("waves")).unwrap();
        store.sync_dir(&clips_dir, &ff).unwrap();

        let items = store.list(&ClipQuery::default()).unwrap();
        assert_eq!(items.len(), 1);
        let rec = &items[0];
        assert_eq!(rec.game, "VALORANT");
        assert_eq!(rec.audio_tracks, 3);
        let meta = rec.audio_meta.as_ref().expect("persisted audio metadata");
        assert_eq!(meta.target, "monitor");
        assert_eq!(meta.track_role(0), Some(encore_common::diagnostics::TrackRole::System));
        assert!(meta.tracks[1].suppressed);
        assert_eq!(meta.tracks[1].reason.as_deref(), Some("chat_off_fullscreen_monitor"));
        assert_eq!(rec.width, 640);
        assert_eq!(rec.height, 360);
        assert!(rec.duration_ms >= 1900 && rec.duration_ms <= 2200);
        assert!(Path::new(&rec.thumb_path).exists());

        assert!(!rec.seen, "freshly indexed clips start unseen");
        store.set_seen(&rec.id).unwrap();
        assert!(store.get(&rec.id).unwrap().seen);
        store.set_favorite(&rec.id, true).unwrap();
        store.update_details(&rec.id, "Ace on Ascent", "Ace", "4k vandal clutch").unwrap();
        let filtered = store
            .list(&ClipQuery {
                search: "ascent".into(),
                game: Some("VALORANT".into()),
                favorites_only: true,
                sort: Some(SortOrder::Newest),
            })
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].tag, "Ace");

        let waves = store.get_waveforms(&rec.id, &ff).unwrap();
        assert_eq!(waves.len(), 3);
        assert_eq!(waves[0].len(), WAVEFORM_BUCKETS);
        assert!(waves[0].iter().copied().fold(0.0f32, f32::max) > 0.1);
        assert!(waves[1].iter().copied().fold(0.0f32, f32::max) < 0.01); // silent middle track
        assert!(waves[2].iter().copied().fold(0.0f32, f32::max) > 0.1);

        // Moving the file to a renamed clips folder keeps its metadata.
        let moved_dir = dir.join("moved");
        std::fs::create_dir_all(&moved_dir).unwrap();
        let moved_path = moved_dir.join("ClipaAe_test_clip.mp4");
        std::fs::rename(&clip_path, &moved_path).unwrap();
        store.sync_dir(&moved_dir, &ff).unwrap();
        let moved = store.list(&ClipQuery::default()).unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].path, moved_path.to_string_lossy());
        assert_eq!(moved[0].title, "Ace on Ascent");
        assert_eq!(moved[0].tag, "Ace");
        assert!(moved[0].favorite);
        assert!(Path::new(&moved[0].thumb_path).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn store_with_one_clip(test_name: &str) -> (PathBuf, PathBuf, ClipStore, PathBuf) {
        let ff = test_ffmpeg();
        let dir = std::env::temp_dir().join(format!("encore_store_{test_name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let clips_dir = dir.join("clips");
        std::fs::create_dir_all(&clips_dir).unwrap();
        std::fs::write(clips_dir.join("clip.mp4"), vec![0u8; 2048]).unwrap();
        let store = ClipStore::open_at(&dir.join("clipaae.db"), &dir.join("thumbs"), &dir.join("waves")).unwrap();
        store.sync_dir(&clips_dir, &ff).unwrap();
        assert_eq!(store.list(&ClipQuery::default()).unwrap().len(), 1);
        (dir, clips_dir, store, ff)
    }

    #[test]
    fn delete_keeps_the_row_when_the_file_cannot_be_removed() {
        let (dir, clips_dir, store, _ff) = store_with_one_clip("delete_blocked");
        let rec = store.list(&ClipQuery::default()).unwrap().remove(0);
        // Replace the clip file with a directory: remove_file fails,
        // so the delete must fail and keep the row instead of
        // resurrecting the clip on the next sync.
        std::fs::remove_file(&rec.path).unwrap();
        std::fs::create_dir(&rec.path).unwrap();
        assert!(store.delete(&rec.id).is_err());
        assert_eq!(store.list(&ClipQuery::default()).unwrap().len(), 1, "row kept");
        // Once the blocker is gone, the same delete succeeds.
        std::fs::remove_dir(&rec.path).unwrap();
        std::fs::write(clips_dir.join("clip.mp4"), vec![0u8; 2048]).unwrap();
        store.delete(&rec.id).unwrap();
        assert!(store.list(&ClipQuery::default()).unwrap().is_empty());
        assert!(!Path::new(&rec.path).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clip_id_with_path_segments_never_reaches_the_filesystem() {
        let (dir, _clips_dir, store, ff) = store_with_one_clip("id_traversal");
        let outside = dir.join("outside.json");
        std::fs::write(&outside, b"[]").unwrap();
        // waveforms_dir is dir/waves, so ../outside would escape it.
        assert!(store.get_waveforms("../outside", &ff).is_err());
        assert!(store.delete("../outside").is_err());
        assert!(store.delete("..\\outside").is_err());
        assert!(outside.exists(), "the file outside the cache is untouched");
        assert_eq!(store.list(&ClipQuery::default()).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_database_is_quarantined_and_replaced_not_fatal() {
        let dir = std::env::temp_dir().join(format!("encore_store_corrupt_db_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("clipaae.db");
        std::fs::write(&db, b"this is not a sqlite database").unwrap();
        // The UI treats an open error as fatal at startup, so a
        // corrupt index must not lock the user out: the damaged file
        // is set aside untouched and a fresh index opens.
        let store = ClipStore::open_at(&db, &dir.join("thumbs"), &dir.join("waves")).unwrap();
        assert!(store.list(&ClipQuery::default()).unwrap().is_empty());
        let quarantined: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(quarantined.len(), 1, "the corrupt file is preserved aside");
        assert_eq!(
            std::fs::read(quarantined[0].path()).unwrap(),
            b"this is not a sqlite database"
        );
        // Reopening the fresh database works and does not re-quarantine.
        drop(store);
        let store = ClipStore::open_at(&db, &dir.join("thumbs"), &dir.join("waves")).unwrap();
        assert!(store.list(&ClipQuery::default()).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
