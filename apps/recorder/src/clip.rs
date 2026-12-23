//! Explicit RAM replay export: compressed MP4 muxing and metadata/faststart stream copy.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// BELOW_NORMAL_PRIORITY_CLASS (processthreadsapi.h): a priority
/// class flag CreateProcess accepts in dwCreationFlags, so the
/// child starts below normal without a SetPriorityClass race.
/// The metadata pass runs while the user is still playing, and on
/// rare-keyframe encoders the trim re-encodes on every save, so
/// FFmpeg must yield the CPU to the game instead of competing
/// with it at normal priority.
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

/// Threads the trim may use for decoding and encoding: half the
/// machine, at least 2 so the save still finishes promptly, at
/// most 4 so a many-core CPU keeps the rest for the game. Without
/// a cap libx264 spawns roughly 1.5 threads per core and the
/// decoder adds its own, which is exactly the CPU spike that
/// makes the game stutter while clipping.
fn trim_threads() -> usize {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    trim_threads_for(cores)
}

fn trim_threads_for(cores: usize) -> usize {
    (cores / 2).clamp(2, 4)
}

pub use encore_common::ffmpeg_path;

/// A replay save that failed. The clip is never silently lost: when a
/// playable file exists on disk, `kept_path` says exactly where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveReplayFailure {
    /// Technical detail for logs and the generic failure notice.
    pub detail: String,
    /// Full path of the playable clip file kept on disk, if any.
    pub kept_path: Option<PathBuf>,
    /// The OS denied a write (error 5 / PermissionDenied), which
    /// usually means mixed elevation created the clips folder.
    pub permission_denied: bool,
    /// The failure happened while publishing (or preparing to publish)
    /// the finished clip, so the user gets the human publish notice
    /// and the `publish_blocked` status instead of a raw error.
    pub publish: bool,
    /// The disk ran out of space, so the notice can name the real
    /// cause and recovery instead of the administrator hint.
    pub disk_full: bool,
}

impl SaveReplayFailure {
    fn plain(detail: String) -> Self {
        let disk_full = looks_like_disk_full(&detail);
        Self { detail, kept_path: None, permission_denied: false, publish: false, disk_full }
    }
}

impl std::fmt::Display for SaveReplayFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.detail)
    }
}

/// A published replay clip. `oversize` is set only when the encoder
/// emitted keyframes so rarely that the clip had to start far before
/// the configured length AND the corrective trim failed, so the
/// notice can tell the user the clip came out longer than configured
/// instead of pretending everything is normal. (requested, actual)
/// in whole seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedReplay {
    pub path: PathBuf,
    pub oversize: Option<(u64, u64)>,
}

/// Excess above both bounds means the encoder's keyframe spacing,
/// not the configured clip length, decided where the clip starts.
/// A healthy 1 s GOP overshoots by under a second; 2 s and 10% keep
/// normal saves on the fast stream-copy path while catching the
/// minutes-long overshoot from rare-keyframe encoders.
fn trim_needed(excess_secs: f64, requested_secs: f64) -> bool {
    excess_secs > 2.0 && excess_secs > requested_secs * 0.10
}

/// Unique temporary sibling for one save attempt: pid + timestamp +
/// counter, so an elevated and a non-elevated instance (or two rapid
/// saves) never collide on the same temporary file.
pub(crate) fn unique_temp_path(parent: &Path, stem: &str, kind: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    parent.join(format!(".tmp_{stem}_{}_{stamp}_{n}_{kind}.mp4", std::process::id()))
}

/// Whether a publish error is worth retrying: the destination or the
/// temporary is momentarily locked/denied (antivirus scan, indexer, a
/// just-closed handle), not permanently unwritable.
fn publish_retryable(error: &std::io::Error) -> bool {
    // 5 = ERROR_ACCESS_DENIED, 32 = ERROR_SHARING_VIOLATION,
    // 33 = ERROR_LOCK_VIOLATION.
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
        || error.kind() == std::io::ErrorKind::PermissionDenied
}

/// Short backoff before publish retry `attempt` (1-based).
fn publish_backoff(attempt: u32) -> std::time::Duration {
    std::time::Duration::from_millis(match attempt {
        1 => 100,
        2 => 200,
        3 => 400,
        _ => 500,
    })
}

fn is_permission_denied(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(5)
}

/// ERROR_DISK_FULL (112): the write failed because the volume is full.
fn is_disk_full(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(112)
}

/// Disk-full evidence inside a formatted error from Media Foundation
/// (HRESULT 0x80070070) or FFmpeg ("No space left on device").
fn looks_like_disk_full(detail: &str) -> bool {
    detail.contains("0x80070070") || detail.to_lowercase().contains("no space left")
}

/// The destination to publish to: `out` itself, or a unique sibling
/// when `out` already exists (never overwrite another clip).
fn publish_destination(out: &Path) -> PathBuf {
    if !out.exists() {
        return out.to_path_buf();
    }
    let parent = out.parent().unwrap_or_else(|| Path::new("."));
    let stem = out.file_stem().unwrap_or_default().to_string_lossy();
    for n in 2..1000 {
        let candidate = parent.join(format!("{stem}_{n}.mp4"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unique_temp_path(parent, &stem, "clip")
}

/// Publish a finished MP4: rename with short retries, then a
/// copy+flush+remove fallback. On total failure the temporary is kept
/// and reported in `kept_path` — the clip is never deleted.
pub(crate) fn publish_file(ready: &Path, out: &Path) -> Result<PathBuf, SaveReplayFailure> {
    let destination = publish_destination(out);
    let mut last_error: Option<std::io::Error> = None;
    for attempt in 1..=5u32 {
        match std::fs::rename(ready, &destination) {
            Ok(()) => return Ok(destination),
            Err(e) => {
                let retryable = publish_retryable(&e);
                last_error = Some(e);
                if !retryable || attempt == 5 {
                    break;
                }
                std::thread::sleep(publish_backoff(attempt));
            }
        }
    }
    // Rename could not do it (cross-volume, locked, denied): copy the
    // bytes, flush them to disk, then remove the temporary. If the
    // remove fails the clip is already saved; only log it.
    let rename_error = last_error.expect("rename was attempted");
    match copy_and_flush(ready, &destination) {
        Ok(()) => {
            if let Err(e) = std::fs::remove_file(ready) {
                eprintln!(
                    "ClipaAe: clip published to {} but the temporary {} could not be removed: {e}",
                    destination.display(),
                    ready.display()
                );
            }
            Ok(destination)
        }
        Err(copy_error) => {
            // A partial copy is not a clip; remove it, keep the good
            // temporary, and report where the clip actually is.
            let _ = std::fs::remove_file(&destination);
            let permission_denied =
                is_permission_denied(&rename_error) || is_permission_denied(&copy_error);
            Err(SaveReplayFailure {
                detail: format!(
                    "publishing replay MP4 failed (rename: {rename_error}; copy: {copy_error}); clip kept at {}",
                    ready.display()
                ),
                kept_path: Some(ready.to_path_buf()),
                permission_denied,
                publish: true,
                disk_full: is_disk_full(&rename_error) || is_disk_full(&copy_error),
            })
        }
    }
}

fn copy_and_flush(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::copy(from, to)?;
    let file = std::fs::OpenOptions::new().write(true).open(to)?;
    file.sync_all()
}

/// How many of a replay snapshot's Media Foundation formats are audio.
/// Falls back to "everything after the video stream" when a format
/// does not answer its major type, so track labelling still happens.
fn count_audio_formats(
    formats: &[windows::Win32::Media::MediaFoundation::IMFMediaType],
) -> usize {
    use windows::Win32::Media::MediaFoundation::{MFMediaType_Audio, MF_MT_MAJOR_TYPE};
    let count = formats
        .iter()
        .filter(|format| unsafe { format.GetGUID(&MF_MT_MAJOR_TYPE) }.is_ok_and(|guid| guid == MFMediaType_Audio))
        .count();
    if count > 0 {
        count
    } else {
        formats.len().saturating_sub(1)
    }
}

/// The stream-copy metadata pass shared by replay saves and screen
/// recordings: faststart, per-track titles/disposition (track 0
/// default), the persisted audio-routing metadata, and the game tag.
/// Metadata and disposition never re-encode.
pub(crate) struct MetadataError {
    pub detail: String,
    pub permission_denied: bool,
}

pub(crate) fn apply_clip_metadata(
    raw: &Path,
    ready: &Path,
    game_name: Option<&str>,
    routing: &encore_common::diagnostics::AudioRoutingInfo,
    audio_tracks: usize,
) -> Result<(), MetadataError> {
    apply_clip_metadata_trim(raw, ready, game_name, routing, audio_tracks, None)
}

/// The metadata pass, optionally trimming `trim` = (start offset,
/// length) in seconds first. The trim path exists for rare-keyframe
/// encoders: the snapshot had to start at a keyframe far before the
/// configured clip length, so the excess head is cut here. Video
/// re-encodes (libx264 veryfast, CRF 18) because an exact cut
/// cannot start mid-GOP by stream copy; audio stays stream copy,
/// its frames are short enough to land on the requested start.
/// Colour tags match the recorder output. The trim runs tamed:
/// below-normal process priority, capped decode and encode
/// threads, and a faster preset, because on rare-keyframe
/// encoders it runs on every save while the game is still going
/// and an untamed re-encode makes the game stutter. At CRF 18
/// veryfast is visually indistinguishable from fast here; the
/// file grows slightly instead.
fn apply_clip_metadata_trim(
    raw: &Path,
    ready: &Path,
    game_name: Option<&str>,
    routing: &encore_common::diagnostics::AudioRoutingInfo,
    audio_tracks: usize,
    trim: Option<(f64, f64)>,
) -> Result<(), MetadataError> {
    let metadata = routing.clip_metadata();
    let titles = routing.track_titles(audio_tracks);
    let mut args: Vec<String> = vec!["-y".into(), "-v".into(), "error".into()];
    if trim.is_some() {
        // Input-side -threads caps the decoder, which otherwise
        // spins up its own pool to chew through the excess head.
        args.extend(["-threads".into(), trim_threads().to_string()]);
    }
    args.extend(["-i".into(), raw.to_string_lossy().into_owned()]);
    if let Some((offset, length)) = trim {
        // Output seeking: decode and discard up to the exact frame,
        // so the published clip starts where the user asked.
        args.extend([
            "-ss".into(),
            format!("{offset:.3}"),
            "-t".into(),
            format!("{length:.3}"),
            "-map".into(),
            "0".into(),
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            "veryfast".into(),
            "-crf".into(),
            "18".into(),
            // Output-side -threads caps the encoder pool.
            "-threads".into(),
            trim_threads().to_string(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-colorspace".into(),
            "bt709".into(),
            "-color_primaries".into(),
            "bt709".into(),
            "-color_trc".into(),
            "iec61966-2-1".into(),
            "-color_range".into(),
            "tv".into(),
            "-c:a".into(),
            "copy".into(),
        ]);
    } else {
        args.extend(["-map".into(), "0".into(), "-c".into(), "copy".into()]);
    }
    args.extend(["-movflags".into(), "+faststart+use_metadata_tags".into()]);
    args.extend(encore_common::diagnostics::audio_stream_ffmpeg_args(&titles, Some(&metadata)));
    if let Some(game) = game_name {
        args.push("-metadata".into());
        args.push(format!("comment=encore_game:{game}"));
    }
    args.push(ready.to_string_lossy().into_owned());
    let result = Command::new(ffmpeg_path())
        .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| MetadataError {
            detail: format!("starting FFmpeg: {e}"),
            permission_denied: is_permission_denied(&e),
        })?;
    if result.status.success() {
        Ok(())
    } else {
        Err(MetadataError {
            detail: String::from_utf8_lossy(&result.stderr).trim().to_string(),
            permission_denied: false,
        })
    }
}

/// Mux a frozen, shared packet snapshot without touching the live encoder.
/// Only this explicit save path creates files; FFmpeg adds metadata/faststart by stream copy,
/// trimming the excess head first when rare keyframes forced the
/// snapshot to start far before the configured clip length.
pub fn save_replay(
    snapshot: crate::encoder::ReplaySnapshot,
    out: &Path,
    game_name: Option<&str>,
    routing: &encore_common::diagnostics::AudioRoutingInfo,
) -> Result<SavedReplay, SaveReplayFailure> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Media::MediaFoundation::*;
    crate::encoder::ensure_com_mta();
    let parent = out
        .parent()
        .ok_or_else(|| SaveReplayFailure::plain("clip output has no parent directory".into()))?;
    std::fs::create_dir_all(parent).map_err(|e| SaveReplayFailure {
        detail: format!("creating clips folder {}: {e}", parent.display()),
        kept_path: None,
        permission_denied: is_permission_denied(&e),
        publish: true,
        disk_full: is_disk_full(&e),
    })?;
    let name = out.file_stem().unwrap_or_default().to_string_lossy();
    let raw = unique_temp_path(parent, &name, "raw");
    let ready = unique_temp_path(parent, &name, "ready");
    let mux = || -> Result<(), crate::encoder::Err> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.unwrap();
            attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            let url = HSTRING::from(raw.as_os_str());
            let writer = MFCreateSinkWriterFromURL(PCWSTR(url.as_ptr()), None, &attrs)?;
            let mut ids = Vec::new();
            for format in &snapshot.formats {
                let id = writer.AddStream(format)?;
                writer.SetInputMediaType(id, format, None)?; // compressed -> identical compressed: no encoder
                ids.push(id);
            }
            writer.BeginWriting()?;
            let base = snapshot
                .packets
                .streams
                .iter()
                .flatten()
                .map(|p| p.info.pts.min(p.info.dts))
                .min()
                .ok_or("empty replay snapshot")?;
            let mut positions = [0usize; encore_encode::STREAMS];
            loop {
                let next = (0..encore_encode::STREAMS)
                    .filter_map(|s| snapshot.packets.streams[s].get(positions[s]).map(|p| (s, p)))
                    .min_by_key(|(_, p)| p.info.dts);
                let Some((stream, packet)) = next else { break };
                let bytes = packet.data.bytes();
                let buffer = MFCreateMemoryBuffer(bytes.len().try_into()?)?;
                let mut address = std::ptr::null_mut();
                buffer.Lock(&mut address, None, None)?;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), address, bytes.len());
                buffer.Unlock()?;
                buffer.SetCurrentLength(bytes.len() as u32)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(packet.info.pts - base)?;
                sample.SetSampleDuration(packet.info.duration)?;
                sample.SetUINT64(&MFSampleExtension_DecodeTimestamp, (packet.info.dts - base) as u64)?;
                if packet.info.keyframe {
                    sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
                }
                // Same transient as the live encoder: retry briefly on
                // MF_E_SAMPLEALLOCATOR_EMPTY instead of failing the save.
                let mut attempt = 0;
                loop {
                    match writer.WriteSample(ids[stream], &sample) {
                        Ok(()) => break,
                        Err(e) if e.code().0 == 0xC00D4A3Eu32 as i32 && attempt < 25 => {
                            attempt += 1;
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                positions[stream] += 1;
            }
            writer.Finalize()?;
        }
        Ok(())
    };
    let audio_tracks = count_audio_formats(&snapshot.formats);
    // Keyframe evidence for the diagnostics zip, on every save: what
    // was asked, what the snapshot spans, and the spacing the
    // encoder actually produced this session.
    let requested_secs = snapshot.packets.requested_duration().as_secs_f64();
    let actual_secs = snapshot.packets.duration().as_secs_f64();
    let excess_secs = snapshot.packets.excess().as_secs_f64();
    let stats = snapshot.packets.keyframes;
    let fmt_interval = |interval: Option<std::time::Duration>| match interval {
        Some(d) => format!("{:.2}s", d.as_secs_f64()),
        None => "none".into(),
    };
    eprintln!(
        "replay save: requested {requested_secs:.1}s, snapshot {actual_secs:.1}s, keyframe excess {excess_secs:.1}s; keyframes count={} last_interval={} max_interval={}",
        stats.count,
        fmt_interval(stats.last_interval),
        fmt_interval(stats.max_interval),
    );
    // The mux rebases timestamps to the earliest packet, which can
    // sit a few frames before the keyframe (B-frame reorder), so
    // the trim offset is measured from that same base.
    let base = snapshot
        .packets
        .streams
        .iter()
        .flatten()
        .map(|p| p.info.pts.min(p.info.dts))
        .min()
        .unwrap_or(snapshot.packets.start);
    let trim_offset_secs =
        (snapshot.packets.requested_start.saturating_sub(base).max(0) as f64) / 10_000_000.0;
    let trim = trim_needed(excess_secs, requested_secs).then_some((trim_offset_secs, requested_secs));
    if trim.is_some() {
        eprintln!("replay save: trimming {excess_secs:.1}s of excess head so the clip matches the configured length");
    }
    let mux_result = mux().map_err(|e| SaveReplayFailure::plain(format!("replay mux failed: {e}")));
    // The raw MP4 now owns the data. Release old packet references before the disk-only
    // metadata/faststart pass, so a slow disk does not unnecessarily starve live history.
    drop(snapshot);
    let mut oversize = None;
    let result = mux_result.and_then(|()| {
        let metadata_result =
            apply_clip_metadata_trim(&raw, &ready, game_name, routing, audio_tracks, trim);
        if let (Err(error), Some(_)) = (&metadata_result, trim) {
            // The trim failed but the long clip itself is fine:
            // publish it whole via the plain metadata pass and tell
            // the user it came out longer than configured. Losing
            // the clip over a corrective step would be worse.
            eprintln!("replay save: excess trim failed ({}); publishing the full clip with a warning", error.detail);
            oversize = Some((requested_secs.round() as u64, actual_secs.round() as u64));
            if let Err(error) = apply_clip_metadata(&raw, &ready, game_name, routing, audio_tracks) {
                return Err(SaveReplayFailure {
                    detail: format!(
                        "replay metadata mux failed: {}; clip kept at {}",
                        error.detail,
                        raw.display()
                    ),
                    kept_path: Some(raw.clone()),
                    permission_denied: error.permission_denied,
                    publish: true,
                    disk_full: looks_like_disk_full(&error.detail),
                });
            }
            return publish_file(&ready, out).map(|path| SavedReplay { path, oversize });
        }
        if let Err(error) = metadata_result {
            // The raw MP4 is a complete, playable clip (only the
            // faststart/metadata pass failed): keep it and say where.
            return Err(SaveReplayFailure {
                detail: format!(
                    "replay metadata mux failed: {}; clip kept at {}",
                    error.detail,
                    raw.display()
                ),
                kept_path: Some(raw.clone()),
                permission_denied: error.permission_denied,
                publish: true,
                disk_full: looks_like_disk_full(&error.detail),
            });
        }
        publish_file(&ready, out).map(|path| SavedReplay { path, oversize })
    });
    match &result {
        Ok(_) => {
            let _ = std::fs::remove_file(&raw);
            let _ = std::fs::remove_file(&ready);
        }
        Err(failure) => {
            // Never delete the file the failure says the clip lives in.
            // A mux failure leaves nothing playable, so its raw goes.
            if failure.kept_path.as_deref() != Some(raw.as_path()) {
                let _ = std::fs::remove_file(&raw);
            }
            if failure.kept_path.as_deref() != Some(ready.as_path()) {
                let _ = std::fs::remove_file(&ready);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io_error(raw: i32) -> std::io::Error {
        std::io::Error::from_raw_os_error(raw)
    }

    #[test]
    fn trim_only_when_keyframe_excess_dwarfs_the_request() {
        // Healthy 1 s GOP on a 15 s clip: stream copy, no trim.
        assert!(!trim_needed(0.9, 15.0));
        // A 2 s GOP overshoot is still normal encoder behaviour.
        assert!(!trim_needed(2.0, 15.0));
        // The AMD report: minutes of excess on a 15 s clip.
        assert!(trim_needed(105.0, 15.0));
        // Long clips tolerate a proportionally larger head.
        assert!(!trim_needed(5.0, 120.0));
        assert!(trim_needed(20.0, 120.0));
    }

    #[test]
    fn trim_threads_stay_a_polite_share_of_the_machine() {
        // Small machines still get 2 so the save finishes.
        assert_eq!(trim_threads_for(2), 2);
        assert_eq!(trim_threads_for(4), 2);
        // Half the machine in the middle range.
        assert_eq!(trim_threads_for(8), 4);
        // Many-core machines cap at 4, the game keeps the rest.
        assert_eq!(trim_threads_for(16), 4);
        assert_eq!(trim_threads_for(32), 4);
    }

    #[test]
    fn publish_retries_only_transient_lock_errors() {
        assert!(publish_retryable(&io_error(5)), "access denied retries");
        assert!(publish_retryable(&io_error(32)), "sharing violation retries");
        assert!(publish_retryable(&io_error(33)), "lock violation retries");
        assert!(!publish_retryable(&io_error(2)), "file not found does not retry");
        assert!(!publish_retryable(&io_error(112)), "disk full does not retry");
        assert!(is_permission_denied(&io_error(5)));
        assert!(!is_permission_denied(&io_error(32)));
    }

    #[test]
    fn publish_backoff_stays_short() {
        assert_eq!(publish_backoff(1), std::time::Duration::from_millis(100));
        assert_eq!(publish_backoff(2), std::time::Duration::from_millis(200));
        assert_eq!(publish_backoff(4), std::time::Duration::from_millis(500));
        let total: std::time::Duration = (1..=4).map(publish_backoff).sum();
        assert!(total <= std::time::Duration::from_millis(1500));
    }

    #[test]
    fn temp_names_are_unique_per_attempt() {
        let dir = Path::new("clips");
        let a = unique_temp_path(dir, "ClipaAe_X", "ready");
        let b = unique_temp_path(dir, "ClipaAe_X", "ready");
        assert_ne!(a, b);
        let name = a.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(".tmp_ClipaAe_X_"), "{name}");
        assert!(name.ends_with("_ready.mp4"), "{name}");
        assert!(name.contains(&std::process::id().to_string()), "{name}");
    }

    #[test]
    fn publish_never_overwrites_an_existing_clip() {
        let dir = std::env::temp_dir().join(format!("clipaae-publish-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ready = dir.join("ready.mp4");
        std::fs::write(&ready, b"new clip").unwrap();
        let out = dir.join("clip.mp4");
        std::fs::write(&out, b"old clip").unwrap();
        let published = publish_file(&ready, &out).unwrap();
        assert_eq!(published, dir.join("clip_2.mp4"));
        assert_eq!(std::fs::read(&out).unwrap(), b"old clip");
        assert_eq!(std::fs::read(&published).unwrap(), b"new clip");
        assert!(!ready.exists(), "the temporary moved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_failure_keeps_the_clip_and_reports_its_path() {
        let dir = std::env::temp_dir().join(format!("clipaae-publish-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ready = dir.join("ready.mp4");
        std::fs::write(&ready, b"precious clip").unwrap();
        // The destination's parent is a file: rename and copy both fail.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"not a folder").unwrap();
        let out = blocker.join("clip.mp4");
        let failure = publish_file(&ready, &out).unwrap_err();
        assert!(failure.publish);
        assert_eq!(failure.kept_path.as_deref(), Some(ready.as_path()));
        assert_eq!(std::fs::read(&ready).unwrap(), b"precious clip", "the clip survives");
        assert!(failure.detail.contains(&ready.display().to_string()), "{}", failure.detail);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
