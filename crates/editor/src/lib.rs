//! Clip trimming, 9:16 vertical export, montage concatenation, and native clipboard sharing.
use std::ffi::OsStr;
use encore_common::platform::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
#[path = "clipboard/windows.rs"]
mod clipboard;
#[cfg(not(windows))]
#[path = "clipboard/portable.rs"]
mod clipboard;
pub use clipboard::copy_file_to_clipboard;

fn run_ffmpeg(ffmpeg: &Path, args: &[&OsStr]) -> Result<(), String> {
    run_ffmpeg_progress(ffmpeg, args, 0.0, &|_| {})
}

/// Run ffmpeg while reporting encode progress (0-100) parsed from its
/// `-progress` stream. `total_secs` is the expected output duration;
/// when it is not positive, only the final 100 is reported.
fn run_ffmpeg_progress(
    ffmpeg: &Path,
    args: &[&OsStr],
    total_secs: f64,
    on_progress: &dyn Fn(u8),
) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Read};
    let mut child = Command::new(ffmpeg)
        .background()
        .args(["-nostats", "-progress", "pipe:1"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run ffmpeg: {e}"))?;
    let mut stderr_pipe = child.stderr.take().expect("stderr piped");
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stderr_pipe.read_to_string(&mut buf);
        buf
    });
    let stdout_pipe = child.stdout.take().expect("stdout piped");
    let mut last_sent: i32 = -1;
    let mut report = |pct: u8| {
        if pct as i32 != last_sent {
            last_sent = pct as i32;
            on_progress(pct);
        }
    };
    report(0);
    for line in BufReader::new(stdout_pipe).lines() {
        let Ok(line) = line else { break };
        if let Some(value) = line
            .strip_prefix("out_time_us=")
            .or_else(|| line.strip_prefix("out_time_ms="))
        {
            if total_secs > 0.0 {
                if let Ok(us) = value.trim().parse::<f64>() {
                    let pct = ((us / 1_000_000.0) / total_secs * 100.0).clamp(0.0, 99.0) as u8;
                    report(pct);
                }
            }
        } else if line.starts_with("progress=end") {
            report(100);
        }
    }
    let status = child.wait().map_err(|e| format!("ffmpeg wait failed: {e}"))?;
    let stderr = stderr_thread.join().unwrap_or_default();
    if status.success() {
        report(100);
        Ok(())
    } else {
        let tail: Vec<&str> = stderr.lines().rev().take(6).collect();
        Err(format!("ffmpeg failed ({}): {}", status, tail.into_iter().rev().collect::<Vec<_>>().join(" | ")))
    }
}

/// One range rule for every export that takes a trim range: finite,
/// non-negative, at least 0.05 s. A NaN end used to slip past the
/// trim check (`NaN <= x` is false) and reach ffmpeg as `-to NaN`.
fn validate_trim_range(start_secs: f64, end_secs: f64) -> Result<(), String> {
    if !start_secs.is_finite() || !end_secs.is_finite()
        || start_secs < 0.0 || end_secs <= start_secs + 0.05
    {
        return Err("Trim range must be finite, non-negative and at least 0.05s".into());
    }
    Ok(())
}

/// Refuse an output path that is the input file itself: ffmpeg runs
/// with `-y`, so exporting onto the source would truncate the clip
/// being read and destroy it.
fn ensure_distinct_output(src: &Path, dst: &Path) -> Result<(), String> {
    let src_abs = std::fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let dst_abs = match std::fs::canonicalize(dst) {
        Ok(p) => p,
        Err(_) => match (dst.parent(), dst.file_name()) {
            (Some(parent), Some(name)) => std::fs::canonicalize(parent)
                .unwrap_or_else(|_| parent.to_path_buf())
                .join(name),
            _ => dst.to_path_buf(),
        },
    };
    if src_abs == dst_abs {
        return Err("Export destination must be different from the source clip".into());
    }
    Ok(())
}

/// A failed export must not leave a partial MP4 behind: the library
/// sync indexes any `.mp4` over 1 KB, so a truncated leftover would
/// appear as a broken clip. A destination that already existed
/// before the export is left alone (ffmpeg `-y` already replaced
/// its contents; deleting it would only hide the failure).
fn remove_partial_output(dst: &Path, existed_before: bool) {
    if !existed_before {
        let _ = std::fs::remove_file(dst);
    }
}

fn h264_encoder_args(encoder: &str) -> Vec<String> {
    let mut args = vec!["-c:v".into(), encoder.into()];
    let quality = match encoder {
        "h264_videotoolbox" => vec!["-b:v", "24M"],
        "h264_nvenc" => vec!["-preset", "p5", "-cq", "18"],
        _ => vec!["-preset", "fast", "-crf", "18"],
    };
    args.extend(quality.into_iter().map(str::to_string));
    args
}

/// Use the platform's hardware encoder, then fall back if it is unavailable.
/// Apple exports must never depend on NVIDIA or receive NVENC/x264 options.
fn run_h264_export(
    ffmpeg: &Path,
    total_secs: f64,
    on_progress: &dyn Fn(u8),
    build_args: impl Fn(&str) -> Vec<String>,
) -> Result<(), String> {
    let hardware = if cfg!(target_os = "macos") { "h264_videotoolbox" } else { "h264_nvenc" };
    let args = build_args(hardware);
    let refs: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    if run_ffmpeg_progress(ffmpeg, &refs, total_secs, on_progress).is_err() {
        let args = build_args("libx264");
        let refs: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        run_ffmpeg_progress(ffmpeg, &refs, total_secs, on_progress)?;
    }
    Ok(())
}

/// Resolve the effective linear gain for track `idx`, returning `0.0` when muted.
fn effective_track_volume(muted_tracks: &[bool], track_volumes: &[f64], idx: usize) -> f64 {
    if *muted_tracks.get(idx).unwrap_or(&false) {
        return 0.0;
    }
    let raw = track_volumes.get(idx).copied().unwrap_or(1.0);
    if raw.is_finite() {
        raw.clamp(0.0, 2.0)
    } else {
        1.0
    }
}

pub struct TrimOpts<'a> {
    pub start_secs: f64,
    pub end_secs: f64,
    pub audio_tracks: u32,
    pub muted_tracks: &'a [bool],
    pub track_volumes: &'a [f64],
    /// Share-copy size budget in bytes (0 = no budget, quality-first
    /// encode). Only `export_share_clip` uses it.
    pub target_bytes: u64,
}

/// One share-encode plan: output geometry, frame rate and video
/// bitrate derived from the size budget and the segment duration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SharePlan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bps: u32,
}

/// Derive the share plan. The video bitrate is what remains of the
/// budget after 8% container/ABR headroom and the 128 kbps audio
/// track, floored at 100 kbps and capped at the source bitrate.
/// Resolution/fps tiers keep long clips watchable instead of
/// starving a 1080p60 encode: >= 4 Mbps stays 1080p60, >= 1.2 Mbps
/// drops to 720p30, >= 600 kbps to 540p30, below that 360p30.
/// Geometry never upscales and fps never exceeds the source.
pub fn share_plan(
    duration_secs: f64,
    target_bytes: u64,
    src_width: u32,
    src_height: u32,
    src_fps: u32,
    src_bitrate_bps: u32,
    has_audio: bool,
) -> SharePlan {
    let total_bps = (target_bytes as f64 * 8.0 / duration_secs.max(0.05)) as u64;
    let audio_bps: u64 = if has_audio { 128_000 } else { 0 };
    let mut video_bps = ((total_bps as f64 * 0.92) as u64).saturating_sub(audio_bps);
    video_bps = video_bps.max(100_000);
    if src_bitrate_bps > 0 {
        video_bps = video_bps.min(src_bitrate_bps as u64);
    }
    let (max_w, max_h, tier_fps) = if video_bps >= 4_000_000 {
        (1920, 1080, 60)
    } else if video_bps >= 1_200_000 {
        (1280, 720, 30)
    } else if video_bps >= 600_000 {
        (960, 540, 30)
    } else {
        (640, 360, 30)
    };
    let (width, height) = fit_within(src_width.max(2), src_height.max(2), max_w, max_h);
    SharePlan {
        width,
        height,
        fps: tier_fps.min(src_fps.max(1)),
        video_bps: video_bps as u32,
    }
}

/// Scale (w, h) down to fit (max_w, max_h), keeping aspect and even
/// dimensions (H.264 requirement); never upscales.
fn fit_within(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w <= max_w && h <= max_h {
        return (even(w), even(h));
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    (even((w as f64 * scale) as u32), even((h as f64 * scale) as u32))
}

fn even(v: u32) -> u32 {
    (v & !1).max(2)
}

/// Probe (width, height, fps, bitrate_bps) of the first video stream
/// by parsing `ffmpeg -i` stderr; zeros when unknown.
fn probe_source(ffmpeg: &Path, src: &Path) -> (u32, u32, u32, u32) {
    let out = Command::new(ffmpeg).args(["-hide_banner", "-i"]).arg(src).output();
    let Ok(out) = out else { return (0, 0, 0, 0) };
    let text = String::from_utf8_lossy(&out.stderr);
    let mut dims = (0u32, 0u32);
    let mut fps = 0u32;
    let mut bitrate = 0u32;
    for line in text.lines() {
        if line.contains("Video:") {
            for token in line.split(|c: char| c == ' ' || c == ',') {
                if let Some((w, h)) = token.split_once('x') {
                    if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) {
                        if w > 0 && h > 0 {
                            dims = (w, h);
                        }
                    }
                }
                if token.ends_with("fps") {
                    if let Ok(v) = token.trim_end_matches("fps").parse::<f64>() {
                        fps = v.round() as u32;
                    }
                }
            }
        }
        if line.contains("bitrate:") {
            if let Some(idx) = line.find("bitrate:") {
                let rest = &line[idx + 8..];
                if let Some(kbps) = rest.split_whitespace().next().and_then(|v| v.parse::<u32>().ok()) {
                    bitrate = kbps * 1000;
                }
            }
        }
    }
    (dims.0, dims.1, fps, bitrate)
}

/// Encoder arguments for a budgeted share encode. NVENC gets the
/// enhanced VBR treatment first (slow preset + multipass + lookahead
/// + AQ buys real quality at low bitrates), then plain NVENC for
/// older GPUs that reject those options, then libx264.
fn share_encoder_args(encoder: &str, plan: &SharePlan) -> Vec<String> {
    let bps = plan.video_bps.to_string();
    let maxrate = (plan.video_bps as u64 * 11 / 10).to_string();
    let bufsize = (plan.video_bps as u64 * 2).to_string();
    let mut args = vec!["-c:v".into(), encoder.into()];
    match encoder {
        "h264_nvenc_enhanced" => {
            args[1] = "h264_nvenc".into();
            args.extend([
                "-preset", "p7", "-multipass", "fullres", "-rc-lookahead", "32",
                "-spatial-aq", "1", "-temporal-aq", "1", "-rc", "vbr",
            ].map(str::to_string));
        }
        "h264_nvenc" => args.extend(["-preset", "p5", "-rc", "vbr"].map(str::to_string)),
        "h264_videotoolbox" => {}
        _ => args.extend(["-preset", "slow"].map(str::to_string)),
    }
    args.extend([
        "-b:v".into(), bps,
        "-maxrate".into(), maxrate,
        "-bufsize".into(), bufsize,
        "-vf".into(), format!("scale={}:{}:flags=lanczos,fps={}", plan.width, plan.height, plan.fps),
    ]);
    args
}

/// Render a shareable MP4 with accurate trim boundaries and one stereo audio mix.
/// Source/editing clips keep their independent tracks; players used for sharing
/// generally play only the first audio stream, so they need a flattened mix.
pub fn export_share_clip(
    ffmpeg: &Path,
    src: &Path,
    dst: &Path,
    opts: &TrimOpts<'_>,
    on_progress: &dyn Fn(u8),
) -> Result<PathBuf, String> {
    validate_trim_range(opts.start_secs, opts.end_secs)
        .map_err(|_| "Share range must be finite, non-negative and at least 0.05s".to_string())?;
    ensure_distinct_output(src, dst)?;
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let dst_existed = dst.exists();

    let mut filter = String::new();
    let mut inputs = String::new();
    for i in 0..opts.audio_tracks as usize {
        let vol = effective_track_volume(opts.muted_tracks, opts.track_volumes, i);
        filter.push_str(&format!(
            "[0:a:{i}]volume={vol:.6},aformat=sample_rates=48000:channel_layouts=stereo[a{i}];"
        ));
        inputs.push_str(&format!("[a{i}]"));
    }
    if opts.audio_tracks > 0 {
        filter.push_str(&format!(
            "{inputs}amix=inputs={}:duration=longest:normalize=0[aout]", opts.audio_tracks
        ));
    }

    let duration = opts.end_secs - opts.start_secs;
    let budgeted = opts.target_bytes > 0;
    let (src_w, src_h, src_fps, src_bps) = if budgeted {
        probe_source(ffmpeg, src)
    } else {
        (0, 0, 0, 0)
    };
    let plan = share_plan(
        duration,
        opts.target_bytes,
        if src_w > 0 { src_w } else { 1920 },
        if src_h > 0 { src_h } else { 1080 },
        if src_fps > 0 { src_fps } else { 60 },
        src_bps,
        opts.audio_tracks > 0,
    );

    let build_args = |codec: &str, plan: &SharePlan| {
        let mut args: Vec<String> = vec![
            "-y".into(), "-ss".into(), format!("{:.6}", opts.start_secs),
            "-i".into(), src.to_string_lossy().into_owned(),
            "-t".into(), format!("{:.6}", duration),
            "-map".into(), "0:v:0".into(),
        ];
        if opts.audio_tracks > 0 {
            args.extend([
                "-filter_complex".into(), filter.clone(), "-map".into(), "[aout]".into(),
                "-c:a".into(), "aac".into(),
                "-b:a".into(), if budgeted { "128k".into() } else { "192k".into() },
                "-ac".into(), "2".into(), "-disposition:a:0".into(), "default".into(),
            ]);
        } else {
            args.push("-an".into());
        }
        // Decoding/re-encoding prevents stream copy from keeping frames before
        // the selection when the trim start falls between source keyframes.
        if budgeted {
            args.extend(share_encoder_args(codec, plan));
        } else {
            args.extend(h264_encoder_args(codec));
        }
        args.extend([
            "-pix_fmt".into(), "yuv420p".into(), "-movflags".into(), "+faststart".into(),
            dst.to_string_lossy().into_owned(),
        ]);
        args
    };

    let run_chain = |plan: &SharePlan| -> Result<(), String> {
        if !budgeted {
            return run_h264_export(ffmpeg, duration, on_progress, |codec| build_args(codec, plan));
        }
        // Budgeted: NVENC enhanced -> NVENC plain -> libx264 (macOS
        // stays on VideoToolbox bitrate mode).
        let chain: &[&str] = if cfg!(target_os = "macos") {
            &["h264_videotoolbox"]
        } else {
            &["h264_nvenc_enhanced", "h264_nvenc", "libx264"]
        };
        let mut last_err = String::new();
        for codec in chain {
            let args = build_args(codec, plan);
            let refs: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            match run_ffmpeg_progress(ffmpeg, &refs, duration, on_progress) {
                Ok(()) => return Ok(()),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    };

    if let Err(e) = run_chain(&plan) {
        remove_partial_output(dst, dst_existed);
        return Err(e);
    }
    if budgeted {
        // ABR can still overshoot on noisy content; one corrective
        // pass scaled by the measured overshoot keeps the copy inside
        // the budget instead of failing the share at the destination.
        let actual = std::fs::metadata(dst).map(|m| m.len()).unwrap_or(0);
        if actual > opts.target_bytes * 105 / 100 {
            let scaled = ((plan.video_bps as f64)
                * (opts.target_bytes as f64 / actual as f64)
                * 0.95) as u32;
            let retry_plan = SharePlan {
                video_bps: scaled.max(100_000),
                ..plan
            };
            if let Err(e) = run_chain(&retry_plan) {
                remove_partial_output(dst, dst_existed);
                return Err(e);
            }
        }
    }
    Ok(dst.to_path_buf())
}

/// The source clip's persisted audio metadata and stream titles, read
/// from `ffmpeg -i` output. Legacy clips report neither and the trim
/// falls back to the historical Game/Chat/Microphone titles.
fn probe_clip_audio(ffmpeg: &Path, src: &Path) -> encore_common::diagnostics::ParsedClipAudio {
    let out = Command::new(ffmpeg).background().args(["-hide_banner", "-i"]).arg(src).output();
    let mut parsed = match out {
        Ok(out) => encore_common::diagnostics::parse_ffmpeg_clip_audio(&String::from_utf8_lossy(&out.stderr)),
        Err(_) => Default::default(),
    };
    // `ffmpeg -i` truncates metadata values at 256 chars, cutting
    // the routing JSON; ffmetadata prints it whole.
    if let Ok(meta_out) = Command::new(ffmpeg)
        .background()
        .args(["-hide_banner", "-i"])
        .arg(src)
        .args(["-f", "ffmetadata", "-"])
        .output()
    {
        if let Some(metadata) =
            encore_common::diagnostics::parse_ffmetadata(&String::from_utf8_lossy(&meta_out.stdout))
        {
            parsed.metadata = Some(metadata);
        }
    }
    parsed
}

/// Trim `src` to `[start_secs, end_secs]`. Uses instant stream copy when all audio tracks stay at 100%;
/// otherwise stream-copies video and applies per-track volume/mute filters while preserving track layout.
/// Both paths label the audio tracks (titles, first audible track
/// as default) and carry the source's persisted audio routing
/// metadata over, so a trimmed monitor clip still says its first
/// track is System.
pub fn trim_clip(
    ffmpeg: &Path,
    src: &Path,
    dst: &Path,
    opts: &TrimOpts<'_>,
    on_progress: &dyn Fn(u8),
) -> Result<PathBuf, String> {
    validate_trim_range(opts.start_secs, opts.end_secs)?;
    ensure_distinct_output(src, dst)?;
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let dst_existed = dst.exists();
    let ss = format!("{:.3}", opts.start_secs);
    let to = format!("{:.3}", opts.end_secs);
    let volumes: Vec<f64> = (0..opts.audio_tracks as usize)
        .map(|i| effective_track_volume(opts.muted_tracks, opts.track_volumes, i))
        .collect();
    let needs_audio_filter = volumes.iter().any(|&v| (v - 1.0).abs() >= 0.005);
    let source_audio = probe_clip_audio(ffmpeg, src);
    let titles = source_audio.titles_for(opts.audio_tracks as usize);
    let silenced: Vec<bool> = volumes.iter().map(|&v| v <= 0.001).collect();
    let label_args = encore_common::diagnostics::audio_stream_ffmpeg_args_silenced(
        &titles,
        source_audio.metadata.as_ref(),
        &silenced,
    );

    if !needs_audio_filter {
        let mut owned: Vec<String> = vec![
            "-y".into(),
            "-ss".into(),
            ss.clone(),
            "-to".into(),
            to.clone(),
            "-i".into(),
            src.to_string_lossy().into_owned(),
            "-map".into(),
            "0".into(),
            "-c".into(),
            "copy".into(),
            "-movflags".into(),
            "+faststart+use_metadata_tags".into(),
        ];
        owned.extend(label_args);
        owned.push(dst.to_string_lossy().into_owned());
        let refs: Vec<&OsStr> = owned.iter().map(OsStr::new).collect();
        if let Err(e) = run_ffmpeg_progress(ffmpeg, &refs, opts.end_secs - opts.start_secs, on_progress) {
            remove_partial_output(dst, dst_existed);
            return Err(e);
        }
    } else {
        let mut owned: Vec<String> = vec![
            "-y".into(),
            "-ss".into(),
            ss,
            "-to".into(),
            to,
            "-i".into(),
            src.to_string_lossy().into_owned(),
            "-map".into(),
            "0:v:0".into(),
            "-c:v".into(),
            "copy".into(),
        ];
        for (i, &vol) in volumes.iter().enumerate() {
            owned.push("-map".into());
            owned.push(format!("0:a:{i}"));
            if vol <= 0.001 {
                owned.push(format!("-filter:a:{i}"));
                owned.push("volume=0".into());
            } else if (vol - 1.0).abs() >= 0.005 {
                owned.push(format!("-filter:a:{i}"));
                owned.push(format!("volume={vol:.3}"));
            }
        }
        owned.extend([
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "192k".into(),
            "-movflags".into(),
            "+faststart+use_metadata_tags".into(),
        ]);
        owned.extend(label_args);
        owned.push(dst.to_string_lossy().into_owned());
        let refs: Vec<&OsStr> = owned.iter().map(OsStr::new).collect();
        if let Err(e) = run_ffmpeg_progress(ffmpeg, &refs, opts.end_secs - opts.start_secs, on_progress) {
            remove_partial_output(dst, dst_existed);
            return Err(e);
        }
    }
    Ok(dst.to_path_buf())
}

pub struct VerticalExportOpts<'a> {
    pub blur_bg: bool,
    /// Normalized [left, top, width, height]; None keeps the 9:16 presets.
    pub crop: Option<[f64; 4]>,
    pub start_secs: Option<f64>,
    pub end_secs: Option<f64>,
    pub audio_tracks: u32,
    pub muted_tracks: &'a [bool],
    pub track_volumes: &'a [f64],
}

/// Export a clip as 1080x1920 vertical 9:16 video (either blurred background + centered gameplay or center crop),
/// mixing all active audio tracks with their individual volumes into a single stereo AAC stream.
pub fn export_vertical_9_16(
    ffmpeg: &Path,
    src: &Path,
    dst: &Path,
    total_secs: f64,
    on_progress: &dyn Fn(u8),
    opts: &VerticalExportOpts<'_>,
) -> Result<PathBuf, String> {
    // An inverted or non-finite range used to be silently dropped
    // (no `-t` argument), exporting the whole clip instead of the
    // selected range without telling the user.
    match (opts.start_secs, opts.end_secs) {
        (Some(start), Some(end)) => validate_trim_range(start, end)?,
        (Some(start), None) if !start.is_finite() || start < 0.0 => {
            return Err("Export start must be finite and non-negative".into());
        }
        (None, Some(end)) if !end.is_finite() || end <= 0.0 => {
            return Err("Export end must be finite and positive".into());
        }
        _ => {}
    }
    ensure_distinct_output(src, dst)?;
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let dst_existed = dst.exists();

    let video_filter = if let Some([x, y, w, h]) = opts.crop {
        if ![x, y, w, h].iter().all(|v| v.is_finite()) || x < 0.0 || y < 0.0 || w <= 0.0 || h <= 0.0 || x + w > 1.000001 || y + h > 1.000001 {
            return Err("Crop must be a finite rectangle inside the source video".into());
        }
        format!("[0:v]crop=w='max(2,trunc(iw*{w:.8}/2)*2)':h='max(2,trunc(ih*{h:.8}/2)*2)':x='trunc(iw*{x:.8}/2)*2':y='trunc(ih*{y:.8}/2)*2',setsar=1[vout]")
    } else if opts.blur_bg {
        "[0:v]split=2[bg][fg];[bg]scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,boxblur=25:5[bgb];[fg]scale=1080:-2[fgs];[bgb][fgs]overlay=(W-w)/2:(H-h)/2[vout]".to_string()
    } else {
        "[0:v]scale=-2:1920:force_original_aspect_ratio=increase,crop=1080:1920[vout]".to_string()
    };

    let active_tracks: Vec<(usize, f64)> = (0..opts.audio_tracks as usize)
        .filter_map(|i| {
            let vol = effective_track_volume(opts.muted_tracks, opts.track_volumes, i);
            (vol > 0.001).then_some((i, vol))
        })
        .collect();

    let mut filter = video_filter.to_string();
    let audio_map: Option<String> = if active_tracks.len() > 1 {
        let mut mix_inputs = String::new();
        for &(i, vol) in &active_tracks {
            if (vol - 1.0).abs() >= 0.005 {
                filter.push_str(&format!(";[0:a:{i}]volume={vol:.3}[a{i}]"));
                mix_inputs.push_str(&format!("[a{i}]"));
            } else {
                mix_inputs.push_str(&format!("[0:a:{i}]"));
            }
        }
        filter.push_str(&format!(
            ";{mix_inputs}amix=inputs={}:duration=longest:normalize=0[aout]",
            active_tracks.len()
        ));
        Some("[aout]".into())
    } else if active_tracks.len() == 1 {
        let (i, vol) = active_tracks[0];
        if (vol - 1.0).abs() >= 0.005 {
            filter.push_str(&format!(";[0:a:{i}]volume={vol:.3}[aout]"));
            Some("[aout]".into())
        } else {
            Some(format!("0:a:{i}"))
        }
    } else {
        None
    };

    let build_args = |codec: &str| -> Vec<String> {
        let mut v = vec!["-y".into()];
        if let Some(s) = opts.start_secs {
            v.push("-ss".into());
            v.push(format!("{s:.3}"));
        }
        if let Some(e) = opts.end_secs {
            let s = opts.start_secs.unwrap_or(0.0);
            if e > s {
                v.push("-t".into());
                v.push(format!("{:.3}", e - s));
            }
        }
        v.extend([
            "-i".into(),
            src.to_string_lossy().into_owned(),
            "-filter_complex".into(),
            filter.clone(),
            "-map".into(),
            "[vout]".into(),
        ]);
        if let Some(ref am) = audio_map {
            v.push("-map".into());
            v.push(am.clone());
            v.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
        } else {
            v.push("-an".into());
        }
        v.extend(h264_encoder_args(codec));
        // Keep exports colour-faithful: BT.709 limited range, matching the
        // recorder's tagged output instead of ffmpeg's untagged defaults.
        v.extend([
            "-pix_fmt".into(), "yuv420p".into(),
            "-colorspace".into(), "bt709".into(),
            "-color_primaries".into(), "bt709".into(),
            "-color_trc".into(), "iec61966-2-1".into(),
            "-color_range".into(), "tv".into(),
            "-movflags".into(), "+faststart".into(), dst.to_string_lossy().into_owned(),
        ]);
        v
    };

    if let Err(e) = run_h264_export(ffmpeg, total_secs, on_progress, build_args) {
        remove_partial_output(dst, dst_existed);
        return Err(e);
    }
    Ok(dst.to_path_buf())
}

/// Concatenate 2+ clips into a montage MP4. Fast stream-copy first, normalizing transcode fallback if formats differ.
pub fn build_montage(
    ffmpeg: &Path,
    inputs: &[PathBuf],
    dst: &Path,
    total_secs: f64,
    on_progress: &dyn Fn(u8),
) -> Result<PathBuf, String> {
    if inputs.len() < 2 {
        return Err("Select at least 2 clips to build a montage".into());
    }
    for input in inputs {
        ensure_distinct_output(input, dst)?;
    }
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let dst_existed = dst.exists();
    let list = dst.with_extension("montage.txt");
    // The concat demuxer script quotes paths with single quotes, so
    // a path containing one (a clips folder like "Davi's clips")
    // must escape it as '\'' or ffmpeg parses the wrong file name
    // and the fast montage path fails.
    let body: String = inputs
        .iter()
        .map(|p| {
            format!(
                "file '{}'\n",
                p.to_string_lossy().replace('\\', "/").replace('\'', "'\\''")
            )
        })
        .collect();
    std::fs::write(&list, body).map_err(|e| e.to_string())?;

    let copy_args = [
        OsStr::new("-y"),
        OsStr::new("-f"),
        OsStr::new("concat"),
        OsStr::new("-safe"),
        OsStr::new("0"),
        OsStr::new("-i"),
        list.as_os_str(),
        OsStr::new("-map"),
        OsStr::new("0"),
        OsStr::new("-c"),
        OsStr::new("copy"),
        OsStr::new("-movflags"),
        OsStr::new("+faststart"),
        dst.as_os_str(),
    ];
    let fast_ok = run_ffmpeg_progress(ffmpeg, &copy_args, total_secs, on_progress).is_ok();
    let _ = std::fs::remove_file(&list);
    if fast_ok {
        return Ok(dst.to_path_buf());
    }

    // Fallback when inputs differ in resolution/FPS/audio track count: scale & normalize to 1080p60 + 1 AAC stereo mix.
    let n = inputs.len();
    let mut owned = vec!["-y".to_string()];
    let mut filter = String::new();
    let mut concat_inputs = String::new();
    for (i, p) in inputs.iter().enumerate() {
        owned.push("-i".into());
        owned.push(p.to_string_lossy().into_owned());
        filter.push_str(&format!(
            "[{i}:v]scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2,fps=60,format=yuv420p,setsar=1[v{i}];"
        ));
        filter.push_str(&format!(
            "[{i}:a:0]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo[a{i}];"
        ));
        concat_inputs.push_str(&format!("[v{i}][a{i}]"));
    }
    filter.push_str(&format!("{concat_inputs}concat=n={n}:v=1:a=1[vout][aout]"));
    owned.extend([
        "-filter_complex".into(),
        filter,
        "-map".into(),
        "[vout]".into(),
        "-map".into(),
        "[aout]".into(),
    ]);
    let build_args = |encoder: &str| {
        let mut args = owned.clone();
        args.extend(h264_encoder_args(encoder));
        args.extend([
            "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
            "-colorspace".into(), "bt709".into(),
            "-color_primaries".into(), "bt709".into(),
            "-color_trc".into(), "iec61966-2-1".into(),
            "-color_range".into(), "tv".into(),
            "-movflags".into(), "+faststart".into(), dst.to_string_lossy().into_owned(),
        ]);
        args
    };
    let fallback = if cfg!(target_os = "macos") {
        run_h264_export(ffmpeg, total_secs, on_progress, build_args)
    } else {
        let args = build_args("libx264");
        let refs: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        run_ffmpeg_progress(ffmpeg, &refs, total_secs, on_progress)
    };
    if let Err(e) = fallback {
        remove_partial_output(dst, dst_existed);
        return Err(e);
    }
    Ok(dst.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ffmpeg() -> PathBuf {
        let ff = encore_common::ffmpeg_path();
        assert!(Command::new(&ff).arg("-version").output().is_ok(), "FFmpeg is required for media tests");
        ff
    }

    fn make_clip(ff: &Path, out: &Path, w: u32, h: u32, secs: u32) {
        let dur = secs.to_string();
        let size = format!("{w}x{h}");
        let st = Command::new(ff)
            .args([
                "-y",
                "-f", "lavfi", "-i", &format!("testsrc=size={size}:rate=30:duration={dur}"),
                "-f", "lavfi", "-i", &format!("sine=frequency=440:sample_rate=48000:duration={dur}"),
                "-f", "lavfi", "-i", &format!("sine=frequency=880:sample_rate=48000:duration={dur}"),
                "-f", "lavfi", "-i", &format!("anullsrc=r=48000:cl=stereo:duration={dur}"),
                "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a",
                "-c:v", "libx264", "-c:a", "aac",
            ])
            .arg(out)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success());
    }

    fn track_peak(ff: &Path, path: &Path, track_idx: usize) -> f64 {
        let map = format!("0:a:{track_idx}");
        let out = Command::new(ff)
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-map", &map, "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1"])
            .output()
            .unwrap();
        assert!(out.status.success(), "ffmpeg peak decode failed for {map}");
        let max = out
            .stdout
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs())
            .max()
            .unwrap_or(0);
        f64::from(max) / 32768.0
    }

    #[test]
    fn effective_track_volume_handles_mute_bounds_and_defaults() {
        assert_eq!(effective_track_volume(&[true, false], &[0.8, 0.4], 0), 0.0);
        assert_eq!(effective_track_volume(&[true, false], &[0.8, 0.4], 1), 0.4);
        assert_eq!(effective_track_volume(&[], &[], 2), 1.0);
        assert_eq!(effective_track_volume(&[false], &[-0.5], 0), 0.0);
        assert_eq!(effective_track_volume(&[false], &[f64::NAN], 0), 1.0);
    }

    #[test]
    fn exports_reject_non_finite_inverted_ranges_and_self_overwrite() {
        let dir = std::env::temp_dir().join(format!("encore_editor_guard_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.mp4");
        std::fs::write(&src, b"precious clip bytes").unwrap();
        let dst = dir.join("out.mp4");
        let missing_ffmpeg = Path::new("ffmpeg-that-does-not-exist");
        let opts = |start_secs: f64, end_secs: f64| TrimOpts {
            start_secs,
            end_secs,
            audio_tracks: 1,
            muted_tracks: &[],
            track_volumes: &[],
            target_bytes: 0,
        };
        // NaN used to pass the trim check and reach ffmpeg as "-to NaN".
        let err = trim_clip(missing_ffmpeg, &src, &dst, &opts(0.0, f64::NAN), &|_| {}).unwrap_err();
        assert!(err.contains("finite"), "{err}");
        let err = trim_clip(missing_ffmpeg, &src, &dst, &opts(-1.0, 5.0), &|_| {}).unwrap_err();
        assert!(err.contains("finite"), "{err}");
        // Exporting onto the source would truncate it with ffmpeg -y.
        let err = trim_clip(missing_ffmpeg, &src, &src, &opts(0.0, 1.0), &|_| {}).unwrap_err();
        assert!(err.contains("different from the source"), "{err}");
        assert_eq!(std::fs::read(&src).unwrap(), b"precious clip bytes");
        // An inverted vertical range used to export the whole clip silently.
        let vertical = |start_secs: Option<f64>, end_secs: Option<f64>| VerticalExportOpts {
            blur_bg: false,
            crop: None,
            start_secs,
            end_secs,
            audio_tracks: 1,
            muted_tracks: &[],
            track_volumes: &[],
        };
        let err = export_vertical_9_16(missing_ffmpeg, &src, &dst, 10.0, &|_| {}, &vertical(Some(5.0), Some(5.0)))
            .unwrap_err();
        assert!(err.contains("finite"), "{err}");
        let err = export_vertical_9_16(missing_ffmpeg, &src, &dst, 10.0, &|_| {}, &vertical(Some(f64::INFINITY), None))
            .unwrap_err();
        assert!(err.contains("finite"), "{err}");
        // A montage must not overwrite one of its inputs either.
        let err = build_montage(missing_ffmpeg, &[src.clone(), dst.clone()], &src, 1.0, &|_| {}).unwrap_err();
        assert!(err.contains("different from the source"), "{err}");
        assert_eq!(std::fs::read(&src).unwrap(), b"precious clip bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn failed_export_removes_the_partial_output() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("encore_editor_partial_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.mp4");
        std::fs::write(&src, b"not really media").unwrap();
        // Fake ffmpeg: probe calls (no -y) succeed quietly; the
        // export call writes a partial file and fails, like a real
        // encode dying mid-write.
        let fake = dir.join("fake-ffmpeg.sh");
        std::fs::write(
            &fake,
            "#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; done\ncase \" $* \" in *\" -y \"*) printf 'partial-bytes' > \"$last\"; echo 'out_time_us=100'; exit 1;; esac\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let dst = dir.join("out.mp4");
        let result = trim_clip(
            &fake,
            &src,
            &dst,
            &TrimOpts {
                start_secs: 0.0,
                end_secs: 1.0,
                audio_tracks: 1,
                muted_tracks: &[],
                track_volumes: &[],
                target_bytes: 0,
            },
            &|_| {},
        );
        assert!(result.is_err());
        assert!(!dst.exists(), "the partial MP4 must not survive a failed export");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn montage_accepts_clip_paths_with_apostrophes() {
        let ff = test_ffmpeg();
        let dir = std::env::temp_dir().join(format!("encore_editor_montage_quote_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let clips = dir.join("Davi's clips");
        std::fs::create_dir_all(&clips).unwrap();
        let mut inputs = Vec::new();
        for name in ["one.mp4", "two.mp4"] {
            let path = clips.join(name);
            // Video-only inputs: the transcode fallback maps [i:a:0]
            // unconditionally and cannot rescue a fast-path failure,
            // so this only passes when the concat list itself parses.
            let st = Command::new(&ff)
                .args([
                    "-y", "-v", "error",
                    "-f", "lavfi", "-i", "color=c=teal:s=320x240:r=30:d=1",
                    "-map", "0:v", "-c:v", "libx264",
                ])
                .arg(&path)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(st.success());
            inputs.push(path);
        }
        let dst = dir.join("montage.mp4");
        build_montage(&ff, &inputs, &dst, 2.0, &|_| {}).unwrap();
        assert!(dst.exists() && std::fs::metadata(&dst).unwrap().len() > 2000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn share_plan_tiers_and_budget() {
        // 90 s at 19 MB -> ~1.55 Mbps video -> 720p30.
        let p = share_plan(90.0, 19_000_000, 1920, 1080, 60, 30_000_000, true);
        assert_eq!((p.width, p.height, p.fps), (1280, 720, 30));
        assert!(p.video_bps > 1_400_000 && p.video_bps < 1_700_000, "{}", p.video_bps);
        // 30 s at 19 MB -> ~4.6 Mbps -> stays 1080p60.
        let p = share_plan(30.0, 19_000_000, 1920, 1080, 60, 30_000_000, true);
        assert_eq!((p.width, p.height, p.fps), (1920, 1080, 60));
        // 90 s at 15 MB (WhatsApp) -> ~1.1 Mbps -> 540p30.
        let p = share_plan(90.0, 15_000_000, 1920, 1080, 60, 30_000_000, true);
        assert_eq!((p.width, p.height, p.fps), (960, 540, 30));
        // Source bitrate caps the plan; fps never exceeds the source.
        let p = share_plan(10.0, 19_000_000, 1280, 720, 30, 2_000_000, true);
        assert_eq!(p.video_bps, 2_000_000);
        assert_eq!(p.fps, 30);
        assert_eq!((p.width, p.height), (1280, 720));
    }

    #[test]
    fn budgeted_share_copy_fits_the_target() {
        let ff = test_ffmpeg();
        let dir = std::env::temp_dir().join(format!("encore_budget_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("noisy.mp4");
        // Noisy 1080p60 source (worst case for ABR overshoot), 20 s.
        let out = Command::new(&ff).args([
            "-y", "-f", "lavfi", "-i", "nullsrc=s=1920x1080:r=60,geq=random(1)*255:128:128",
            "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
            "-t", "20", "-c:v", "libx264", "-preset", "ultrafast", "-b:v", "30M",
            "-c:a", "aac", "-shortest",
        ]).arg(&src).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let dst = dir.join("share.mp4");
        export_share_clip(&ff, &src, &dst, &TrimOpts {
            start_secs: 0.0, end_secs: 20.0, audio_tracks: 1,
            muted_tracks: &[], track_volumes: &[], target_bytes: 4_000_000,
        }, &|_| {}).unwrap();
        let size = std::fs::metadata(&dst).unwrap().len();
        assert!(size <= 4_200_000, "share copy {size} bytes exceeds 4 MB budget");
        let probe = Command::new(&ff).args(["-hide_banner", "-i"]).arg(&dst).output().unwrap();
        let probe = String::from_utf8_lossy(&probe.stderr);
        assert!(probe.contains("720"), "expected 720p tier: {probe}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn share_renders_exact_range_and_all_three_sources_in_one_audio_stream() {
        let ff = test_ffmpeg();
        let dir = std::env::temp_dir().join(format!("encore_share_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source.mp4");
        let output = Command::new(&ff).args([
            "-y", "-f", "lavfi", "-i",
            "color=c=red:s=320x180:r=30:d=3,drawbox=color=blue:t=fill:enable='gte(t,1)'",
            "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=3",
            "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000:duration=3",
            "-f", "lavfi", "-i", "sine=frequency=1320:sample_rate=48000:duration=3",
            "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a",
            "-c:v", "libx264", "-g", "300", "-sc_threshold", "0", "-c:a", "aac",
        ]).arg(&src).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let original = std::fs::read(&src).unwrap();

        let opts = TrimOpts {
            start_secs: 1.25, end_secs: 2.05, audio_tracks: 3,
            muted_tracks: &[], track_volumes: &[], target_bytes: 0,
        };
        let mixed = dir.join("mixed.mp4");
        export_share_clip(&ff, &src, &mixed, &opts, &|_| {}).unwrap();

        let decode_audio = |path: &Path| {
            let out = Command::new(&ff).args(["-v", "error", "-i"]).arg(path)
                .args(["-map", "0:a:0", "-ac", "1", "-ar", "48000", "-f", "f32le", "pipe:1"])
                .output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            out.stdout.chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()) as f64).collect::<Vec<_>>()
        };
        let tone_amplitude = |samples: &[f64], hz: f64| {
            // Ignore AAC boundary padding; detect each source independently.
            let samples = &samples[4800..samples.len() - 4800];
            let (mut re, mut im) = (0.0, 0.0);
            for (i, sample) in samples.iter().enumerate() {
                let phase = std::f64::consts::TAU * hz * i as f64 / 48000.0;
                re += sample * phase.cos();
                im += sample * phase.sin();
            }
            2.0 * re.hypot(im) / samples.len() as f64
        };
        let samples = decode_audio(&mixed);
        assert!((samples.len() as f64 / 48000.0 - 0.8).abs() < 0.05);
        for hz in [440.0, 880.0, 1320.0] {
            assert!(tone_amplitude(&samples, hz) > 0.06, "missing source tone {hz}");
        }
        let info = Command::new(&ff).args(["-hide_banner", "-i"]).arg(&mixed).output().unwrap();
        let info = String::from_utf8_lossy(&info.stderr);
        assert_eq!(info.matches("Audio:").count(), 1, "{info}");
        assert!(info.contains("stereo"), "{info}");

        // The trim starts after the red section, between the source's keyframes.
        let frame = Command::new(&ff).args(["-v", "error", "-i"]).arg(&mixed)
            .args(["-map", "0:v:0", "-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
            .output().unwrap();
        assert!(frame.status.success());
        assert!(frame.stdout[2] > 200 && frame.stdout[0] < 30, "trim retained pre-selection frames");

        let levels = dir.join("levels.mp4");
        export_share_clip(&ff, &src, &levels, &TrimOpts {
            muted_tracks: &[true, false, false], track_volumes: &[1.0, 0.25, 0.5], ..opts
        }, &|_| {}).unwrap();
        let levels = decode_audio(&levels);
        assert!(tone_amplitude(&levels, 440.0) < 0.003, "game mute ignored");
        for (hz, gain) in [(880.0, 0.25), (1320.0, 0.5)] {
            let ratio = tone_amplitude(&levels, hz) / tone_amplitude(&samples, hz);
            assert!((ratio - gain).abs() < 0.04, "volume ignored for {hz}: {ratio}");
        }

        let silent = dir.join("silent.mp4");
        export_share_clip(&ff, &src, &silent, &TrimOpts {
            muted_tracks: &[true, true, true], ..opts
        }, &|_| {}).unwrap();
        assert!(track_peak(&ff, &silent, 0) < 0.001);

        let no_audio = dir.join("no_audio.mp4");
        let video = Command::new(&ff).args(["-y", "-i"]).arg(&src)
            .args(["-map", "0:v:0", "-c", "copy", "-an"]).arg(&no_audio).output().unwrap();
        assert!(video.status.success());
        let video_share = dir.join("video_share.mp4");
        export_share_clip(&ff, &no_audio, &video_share, &TrimOpts { audio_tracks: 0, ..opts }, &|_| {}).unwrap();
        let probe = Command::new(&ff).args(["-hide_banner", "-i"]).arg(&video_share).output().unwrap();
        let probe = String::from_utf8_lossy(&probe.stderr);
        assert!(probe.contains("Video:") && !probe.contains("Audio:"), "{probe}");

        for (start, end) in [(f64::NAN, 2.0), (0.0, f64::INFINITY), (-1.0, 2.0), (2.0, 1.0)] {
            assert!(export_share_clip(&ff, &src, &mixed, &TrimOpts {
                start_secs: start, end_secs: end, ..opts
            }, &|_| {}).is_err());
        }
        assert_eq!(std::fs::read(&src).unwrap(), original, "source clip was modified");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// (title, is_default) per audio stream, from `ffmpeg -i` output.
    fn audio_stream_labels(ff: &Path, path: &Path) -> Vec<(Option<String>, bool)> {
        let out = Command::new(ff).args(["-hide_banner", "-i"]).arg(path).output().unwrap();
        let text = String::from_utf8_lossy(&out.stderr);
        let parsed = encore_common::diagnostics::parse_ffmpeg_clip_audio(&text);
        let mut defaults = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.contains("Stream #") && trimmed.contains("Audio:") {
                defaults.push(trimmed.contains("(default)"));
            }
        }
        parsed
            .stream_titles
            .into_iter()
            .zip(defaults)
            .collect()
    }

    #[test]
    fn trim_writes_track_titles_disposition_and_preserves_audio_metadata() {
        let ff = test_ffmpeg();
        let dir = std::env::temp_dir().join(format!("encore_trim_labels_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("monitor.mp4");
        // A monitor-capture clip: System/Chat/Microphone titles and
        // the persisted routing metadata, distinct tones per track.
        let metadata = encore_common::diagnostics::AudioClipMetadata {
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
                    i: 0, role: "system".into(), source_kind: "loopback_device".into(),
                    source: "default".into(), suppressed: false, reason: None,
                },
                encore_common::diagnostics::ClipTrackMetadata {
                    i: 1, role: "chat".into(), source_kind: "none".into(),
                    source: String::new(), suppressed: true,
                    reason: Some("chat_off_fullscreen_monitor".into()),
                },
                encore_common::diagnostics::ClipTrackMetadata {
                    i: 2, role: "microphone".into(), source_kind: "capture_device".into(),
                    source: "default".into(), suppressed: false, reason: None,
                },
            ],
        };
        let metadata_arg = format!(
            "{}={}",
            encore_common::diagnostics::CLIP_AUDIO_METADATA_KEY,
            metadata.to_metadata_value()
        );
        let st = Command::new(&ff)
            .args([
                "-y",
                "-f", "lavfi", "-i", "testsrc=size=320x180:rate=30:duration=3",
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=3",
                "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000:duration=3",
                "-f", "lavfi", "-i", "sine=frequency=1320:sample_rate=48000:duration=3",
                "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a",
                "-c:v", "libx264", "-c:a", "aac",
                "-metadata", &metadata_arg,
                "-metadata:s:a:0", "title=System",
                "-metadata:s:a:1", "title=Chat",
                "-metadata:s:a:2", "title=Microphone",
                "-movflags", "+faststart+use_metadata_tags",
            ])
            .arg(&src)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success());

        // Stream-copy trim (all volumes at 100%).
        let copied = dir.join("copied.mp4");
        trim_clip(&ff, &src, &copied, &TrimOpts {
            start_secs: 0.5, end_secs: 2.5, audio_tracks: 3,
            muted_tracks: &[], track_volumes: &[], target_bytes: 0,
        }, &|_| {}).unwrap();
        assert_eq!(
            audio_stream_labels(&ff, &copied),
            [
                (Some("System".to_string()), true),
                (Some("Chat".to_string()), false),
                (Some("Microphone".to_string()), false),
            ],
            "stream-copy trim must label tracks with only track 0 default"
        );
        let parsed = probe_clip_audio(&ff, &copied);
        assert_eq!(parsed.metadata.as_ref(), Some(&metadata), "routing metadata survives the trim");
        // Content stayed on its own track through the copy.
        assert!(track_peak(&ff, &copied, 0) > 0.05);
        assert!(track_peak(&ff, &copied, 1) > 0.05);
        assert!(track_peak(&ff, &copied, 2) > 0.05);

        // Filtered trim (chat zeroed): labels and metadata still hold,
        // and zeroing Chat silences only track 1.
        let filtered = dir.join("filtered.mp4");
        trim_clip(&ff, &src, &filtered, &TrimOpts {
            start_secs: 0.5, end_secs: 2.5, audio_tracks: 3,
            muted_tracks: &[false, true, false], track_volumes: &[1.0, 1.0, 1.0], target_bytes: 0,
        }, &|_| {}).unwrap();
        assert_eq!(
            audio_stream_labels(&ff, &filtered),
            [
                (Some("System".to_string()), true),
                (Some("Chat".to_string()), false),
                (Some("Microphone".to_string()), false),
            ]
        );
        assert_eq!(probe_clip_audio(&ff, &filtered).metadata.as_ref(), Some(&metadata));
        assert!(track_peak(&ff, &filtered, 0) > 0.05, "System keeps its content");
        assert!(track_peak(&ff, &filtered, 1) < 0.005, "zeroed Chat is silent");
        assert!(track_peak(&ff, &filtered, 2) > 0.05);

        // Primary muted in the editor: the default disposition moves
        // to the first audible track. Chat is capture-suppressed in
        // the metadata, so Microphone becomes the default an
        // external player opens with instead of silence.
        let primary_muted = dir.join("primary_muted.mp4");
        trim_clip(&ff, &src, &primary_muted, &TrimOpts {
            start_secs: 0.5, end_secs: 2.5, audio_tracks: 3,
            muted_tracks: &[true, false, false], track_volumes: &[1.0, 1.0, 1.0], target_bytes: 0,
        }, &|_| {}).unwrap();
        assert_eq!(
            audio_stream_labels(&ff, &primary_muted),
            [
                (Some("System".to_string()), false),
                (Some("Chat".to_string()), false),
                (Some("Microphone".to_string()), true),
            ],
            "muted primary must not stay the default track"
        );
        assert!(track_peak(&ff, &primary_muted, 0) < 0.005, "muted System is silent");
        assert!(track_peak(&ff, &primary_muted, 2) > 0.05, "Microphone keeps its content");

        // A legacy clip without metadata gets the historical titles.
        let legacy = dir.join("legacy.mp4");
        make_clip(&ff, &legacy, 320, 180, 2);
        let legacy_trim = dir.join("legacy_trim.mp4");
        trim_clip(&ff, &legacy, &legacy_trim, &TrimOpts {
            start_secs: 0.0, end_secs: 1.5, audio_tracks: 3,
            muted_tracks: &[], track_volumes: &[], target_bytes: 0,
        }, &|_| {}).unwrap();
        assert_eq!(
            audio_stream_labels(&ff, &legacy_trim),
            [
                (Some("Game".to_string()), true),
                (Some("Chat".to_string()), false),
                (Some("Microphone".to_string()), false),
            ]
        );
        assert!(probe_clip_audio(&ff, &legacy_trim).metadata.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_crop_exports_selected_dimensions_and_rejects_invalid_bounds() {
        let ff = test_ffmpeg();
        let dir = std::env::temp_dir().join(format!("encore_crop_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source.mp4");
        let dst = dir.join("crop.mp4");
        make_clip(&ff, &src, 640, 360, 1);
        let mut opts = VerticalExportOpts { crop: Some([0.25, 0.0, 0.5, 1.0]), blur_bg: false, start_secs: Some(0.0), end_secs: Some(0.5), audio_tracks: 3, muted_tracks: &[false, true, true], track_volumes: &[0.5, 1.0, 1.0] };
        export_vertical_9_16(&ff, &src, &dst, 3.0, &|_| {}, &opts).unwrap();
        let probe = Command::new(&ff).args(["-i", dst.to_str().unwrap(), "-f", "null", "-"]).output().unwrap();
        let info = String::from_utf8_lossy(&probe.stderr);
        assert!(probe.status.success() && info.contains("320x360"), "{info}");
        for invalid in [[0.9, 0.0, 0.5, 1.0], [0.0, 0.0, -0.5, 1.0], [f64::NAN, 0.0, 0.5, 1.0]] {
            opts.crop = Some(invalid);
            assert!(export_vertical_9_16(&ff, &src, &dir.join("invalid.mp4"), 3.0, &|_| {}, &opts).is_err());
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trim_vertical_9_16_and_montage_produce_valid_mp4s() {
        let ff = test_ffmpeg();
        let dir = std::env::temp_dir().join(format!("encore_editor_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let src1 = dir.join("c1.mp4");
        let src2 = dir.join("c2.mp4");
        make_clip(&ff, &src1, 1280, 720, 3);
        make_clip(&ff, &src2, 640, 360, 2);

        let trimmed = dir.join("trimmed.mp4");
        let progress_seen = std::sync::Mutex::new(Vec::new());
        trim_clip(
            &ff,
            &src1,
            &trimmed,
            &TrimOpts {
                start_secs: 0.5,
                end_secs: 2.0,
                audio_tracks: 3,
                muted_tracks: &[false, true, false],
                track_volumes: &[0.25, 1.0, 1.0],
                target_bytes: 0,
            },
            &|pct| progress_seen.lock().unwrap().push(pct),
        )
        .unwrap();
        let progress_seen = progress_seen.into_inner().unwrap();
        assert_eq!(progress_seen.first(), Some(&0));
        assert_eq!(progress_seen.last(), Some(&100));
        assert!(trimmed.exists() && std::fs::metadata(&trimmed).unwrap().len() > 5000);
        let p0 = track_peak(&ff, &trimmed, 0);
        let p1 = track_peak(&ff, &trimmed, 1);
        let p2 = track_peak(&ff, &trimmed, 2);
        assert!(p0 > 0.01 && p0 < 0.08, "expected track 0 attenuated to ~25%, got {p0}");
        assert!(p1 < 0.005, "expected muted track 1 to be silent, got {p1}");
        assert!(p2 < 0.005, "expected silent source track 2 to stay silent, got {p2}");

        let vert = dir.join("vertical.mp4");
        export_vertical_9_16(
            &ff,
            &src1,
            &vert,
            1.5,
            &|_| {},
            &VerticalExportOpts {
                crop: None,
                blur_bg: true,
                start_secs: Some(0.0),
                end_secs: Some(1.5),
                audio_tracks: 3,
                muted_tracks: &[false, false, true],
                track_volumes: &[0.35, 0.80, 1.0],
            },
        )
        .unwrap();
        let probe = Command::new(&ff)
            .args(["-i", vert.to_str().unwrap(), "-f", "null", "-"])
            .output()
            .unwrap();
        let txt = String::from_utf8_lossy(&probe.stderr);
        assert!(txt.contains("1080x1920"), "expected 1080x1920 output:\n{txt}");
        assert!(track_peak(&ff, &vert, 0) > 0.02, "expected mixed vertical audio");

        // Single active track with custom volume.
        let vert_single = dir.join("vertical_single.mp4");
        export_vertical_9_16(
            &ff,
            &src1,
            &vert_single,
            1.0,
            &|_| {},
            &VerticalExportOpts {
                crop: None,
                blur_bg: false,
                start_secs: Some(0.0),
                end_secs: Some(1.0),
                audio_tracks: 3,
                muted_tracks: &[false, true, true],
                track_volumes: &[0.3, 1.0, 1.0],
            },
        )
        .unwrap();
        let vs_peak = track_peak(&ff, &vert_single, 0);
        assert!(vs_peak > 0.01 && vs_peak < 0.09, "expected single attenuated track, got {vs_peak}");

        // All tracks silenced via 0.0 volume produces valid video-only 9:16 MP4.
        let vert_silent = dir.join("vertical_silent.mp4");
        export_vertical_9_16(
            &ff,
            &src1,
            &vert_silent,
            1.0,
            &|_| {},
            &VerticalExportOpts {
                crop: None,
                blur_bg: false,
                start_secs: Some(0.0),
                end_secs: Some(1.0),
                audio_tracks: 3,
                muted_tracks: &[false, false, false],
                track_volumes: &[0.0, 0.0, 0.0],
            },
        )
        .unwrap();
        assert!(vert_silent.exists() && std::fs::metadata(&vert_silent).unwrap().len() > 2000);

        let montage = dir.join("montage.mp4");
        build_montage(&ff, &[src1.clone(), src2], &montage, 5.0, &|_| {}).unwrap();
        assert!(montage.exists() && std::fs::metadata(&montage).unwrap().len() > 10000);

        // Verify CF_HDROP clipboard copy succeeds in user session (or check clean result).
        // Clipboard integration is verified manually in a native desktop session.

        let _ = std::fs::remove_dir_all(&dir);
    }
}
