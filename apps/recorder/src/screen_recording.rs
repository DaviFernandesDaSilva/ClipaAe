//! A user-controlled screen recording writes directly to disk for its entire session.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use encore_common::ipc::{RecorderStatus, ScreenRecordingState};
use encore_common::Config;

use crate::clock;
use crate::encoder::{Err, MfGpu, SampleWriter};
use crate::notify::{SaveNotifier, SaveOutcome};
use crate::recorder::{self, CaptureControl, CaptureTarget};
use crate::target;

const METER_REQUEST_WINDOW_100NS: i64 = 3_500_000;

#[derive(Default)]
struct RecordingClock {
    elapsed: Duration,
    running_since: Option<Instant>,
}

impl RecordingClock {
    fn elapsed_at(&self, now: Instant) -> Duration {
        self.elapsed
            + self.running_since.map_or(Duration::ZERO, |started| {
                now.saturating_duration_since(started)
            })
    }

    fn resume(&mut self, now: Instant) {
        self.running_since.get_or_insert(now);
    }

    fn pause(&mut self, now: Instant) {
        self.elapsed = self.elapsed_at(now);
        self.running_since = None;
    }
}

#[derive(Clone)]
pub(crate) struct ScreenSession {
    status: Arc<Mutex<RecorderStatus>>,
    clock: Arc<Mutex<RecordingClock>>,
    meter_until: Arc<AtomicI64>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    notifier: SaveNotifier,
}

impl ScreenSession {
    pub(crate) fn new(
        status: Arc<Mutex<RecorderStatus>>,
        on_change: Arc<dyn Fn() + Send + Sync>,
        notifier: SaveNotifier,
    ) -> Self {
        Self {
            status,
            clock: Arc::new(Mutex::new(RecordingClock::default())),
            meter_until: Arc::new(AtomicI64::new(0)),
            on_change,
            notifier,
        }
    }

    pub(crate) fn meters_requested(&self, now_qpc: i64) -> bool {
        now_qpc < self.meter_until.load(Ordering::Relaxed)
    }

    pub(crate) fn recording(&self) {
        let mut status = self.status.lock().unwrap();
        if status.screen_recording.state == ScreenRecordingState::Starting {
            self.clock.lock().unwrap().resume(Instant::now());
            status.screen_recording.state = ScreenRecordingState::Recording;
            drop(status);
            (self.on_change)();
        }
    }

    pub(crate) fn saving(&self) {
        let mut status = self.status.lock().unwrap();
        self.clock.lock().unwrap().pause(Instant::now());
        status.screen_recording.state = ScreenRecordingState::Saving;
        drop(status);
        (self.on_change)();
    }

    pub(crate) fn finished(&self, result: Result<Option<SavedRecording>, Err>) {
        let mut status = self.status.lock().unwrap();
        self.clock.lock().unwrap().pause(Instant::now());
        let recording = &mut status.screen_recording;
        recording.state = ScreenRecordingState::Idle;
        recording.target = None;
        recording.capture_method = None;
        let outcome = match result {
            Ok(Some(saved)) => {
                println!("Saved screen recording: {}", saved.path.display());
                recording.last_file = Some(saved.path.to_string_lossy().into_owned());
                recording.error = saved
                    .interruption
                    .map(|error| format!("{error}. The recording was saved up to that point."));
                Some(SaveOutcome::RecordingSaved(saved.path))
            }
            Ok(None) => None,
            Err(error) => {
                eprintln!("Screen recording: {error}");
                recording.error = Some(error.to_string());
                Some(SaveOutcome::RecordingFailed(error.to_string()))
            }
        };
        drop(status);
        (self.on_change)();
        if let Some(outcome) = outcome {
            (self.notifier)(outcome);
        }
    }
}

pub(crate) struct ScreenRecorder {
    session: ScreenSession,
    capture: Option<CaptureControl>,
}

impl ScreenRecorder {
    pub(crate) fn new(session: ScreenSession) -> Self {
        Self {
            session,
            capture: None,
        }
    }

    pub(crate) fn start(&mut self, config: &Config) -> Result<(), String> {
        let chat_off_from_profile = config.recording.chat_off_fullscreen.is_some();
        let config = config.for_recording();
        let (target, name) = target::recording_target(&config)?;
        self.start_target(target, name, &config, chat_off_from_profile)
    }

    pub(crate) fn status_snapshot(&self) -> RecorderStatus {
        let status = self.session.status.lock().unwrap();
        if status.screen_recording.state == ScreenRecordingState::Recording {
            // A visible recording bar polls every 100 ms. Stop measuring peaks
            // shortly after its last request, keeping PCM capture independent of the UI.
            self.session
                .meter_until
                .store(clock::qpc_100ns() + METER_REQUEST_WINDOW_100NS, Ordering::Relaxed);
        }
        let elapsed = self
            .session
            .clock
            .lock()
            .unwrap()
            .elapsed_at(Instant::now());
        let mut snapshot = status.clone();
        snapshot.screen_recording.elapsed_ms = elapsed.as_millis() as u64;
        snapshot
    }

    pub(crate) fn start_target(
        &mut self,
        target: CaptureTarget,
        name: String,
        config: &Config,
        chat_off_from_profile: bool,
    ) -> Result<(), String> {
        {
            let mut status = self.session.status.lock().unwrap();
            let recording = &mut status.screen_recording;
            if recording.state != ScreenRecordingState::Idle {
                return Err("A screen recording is already in progress".into());
            }
            recording.state = ScreenRecordingState::Starting;
            recording.target = Some(name);
            recording.capture_method = None;
            recording.error = None;
            recording.audio_warnings = Default::default();
            recording.audio_peaks = Default::default();
            recording.elapsed_ms = 0;
            self.session.meter_until.store(0, Ordering::Relaxed);
            *self.session.clock.lock().unwrap() = RecordingClock::default();
        }
        (self.session.on_change)();
        drop(self.capture.take());
        match recorder::start_screen(
            target,
            config,
            chat_off_from_profile,
            self.session.status.clone(),
            self.session.clone(),
        ) {
            Ok(capture) => self.capture = Some(capture),
            Err(error) => {
                let mut status = self.session.status.lock().unwrap();
                status.screen_recording.state = ScreenRecordingState::Idle;
                status.screen_recording.target = None;
                drop(status);
                (self.session.on_change)();
                return Err(format!("Could not start screen recording: {error}"));
            }
        }
        Ok(())
    }

    pub(crate) fn stop(&self) {
        let mut status = self.session.status.lock().unwrap();
        if let (
            Some(capture),
            ScreenRecordingState::Starting
            | ScreenRecordingState::Recording
            | ScreenRecordingState::Paused,
        ) = (&self.capture, status.screen_recording.state)
        {
            self.session.clock.lock().unwrap().pause(Instant::now());
            status.screen_recording.state = ScreenRecordingState::Saving;
            drop(status);
            capture.request_stop();
            (self.session.on_change)();
        }
    }

    pub(crate) fn toggle(&mut self, config: &Config) {
        let state = self.session.status.lock().unwrap().screen_recording.state;
        if state == ScreenRecordingState::Idle {
            if let Err(error) = self.start(config) {
                // The hotkey/tray path has no caller to report to, so the
                // failure also goes out as a save outcome: balloon, sound
                // and overlay announce it exactly like a failed save.
                // (The IPC path returns the error to the UI instead and
                // never reaches this branch.)
                self.session.status.lock().unwrap().screen_recording.error = Some(error.clone());
                (self.session.on_change)();
                (self.session.notifier)(SaveOutcome::RecordingFailed(error));
            }
        } else {
            self.stop();
        }
    }

    pub(crate) fn pause(&self, paused: bool) -> Result<(), String> {
        let mut status = self.session.status.lock().unwrap();
        let wanted = if paused {
            ScreenRecordingState::Paused
        } else {
            ScreenRecordingState::Recording
        };
        let state = &mut status.screen_recording.state;
        if !matches!(
            *state,
            ScreenRecordingState::Recording | ScreenRecordingState::Paused
        ) {
            return Err("The recording is not active".into());
        }
        *state = wanted;
        let now = Instant::now();
        {
            let mut clock = self.session.clock.lock().unwrap();
            if paused {
                clock.pause(now);
            } else {
                clock.resume(now);
            }
        }
        status.screen_recording.audio_peaks = Default::default();
        drop(status);
        (self.session.on_change)();
        Ok(())
    }

    pub(crate) fn shutdown(&mut self) {
        self.stop();
        drop(self.capture.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_clock_runs_independently_of_frames_and_excludes_pauses() {
        let start = Instant::now();
        let mut clock = RecordingClock::default();
        clock.resume(start);
        assert_eq!(
            clock.elapsed_at(start + Duration::from_secs(7)),
            Duration::from_secs(7)
        );
        clock.pause(start + Duration::from_secs(8));
        assert_eq!(
            clock.elapsed_at(start + Duration::from_secs(18)),
            Duration::from_secs(8)
        );
        clock.resume(start + Duration::from_secs(20));
        clock.resume(start + Duration::from_secs(21));
        assert_eq!(
            clock.elapsed_at(start + Duration::from_secs(22)),
            Duration::from_secs(10)
        );
    }
}

pub(crate) struct SavedRecording {
    pub(crate) path: PathBuf,
    interruption: Option<String>,
}

pub(crate) struct RecordingFile {
    output: PathBuf,
    temporary: PathBuf,
    keep_temporary: bool,
}

impl RecordingFile {
    pub(crate) fn new(folder: &Path, target: CaptureTarget, filename_pattern: &str) -> Result<Self, Err> {
        fs::create_dir_all(folder)
            .map_err(|error| format!("Could not create the clips folder: {error}"))?;
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let label = match target {
            CaptureTarget::Monitor(_) => "Screen Recording",
            CaptureTarget::Window(_) => "Game Recording",
        };
        let name = encore_common::format_clip_filename(
            filename_pattern,
            label,
            &crate::recorder::local_filename_parts(),
        );
        let output = crate::recorder::unique_clip_path(folder, &name);
        let temporary = folder.join(format!(".tmp_screen_recording_{stamp}.mp4"));
        Ok(Self {
            output,
            temporary,
            keep_temporary: false,
        })
    }

    pub(crate) fn open(
        &self,
        gpu: &MfGpu,
        input: (u32, u32),
        height: u32,
        fps: u32,
        quality: encore_common::RecordingQuality,
    ) -> Result<SampleWriter, Err> {
        let output = encore_common::scale_dimensions(input.0, input.1, height);
        let bitrate = encore_common::target_bitrate(output.0, output.1, fps, quality);
        SampleWriter::open(gpu, &self.temporary, input, output, fps, bitrate, 3)
            .map_err(|error| format!("Could not open the screen recording file: {error}").into())
    }

    pub(crate) fn finalize(
        mut self,
        writer: SampleWriter,
        interruption: Option<String>,
        routing: &encore_common::diagnostics::AudioRoutingInfo,
    ) -> Result<SavedRecording, Err> {
        self.keep_temporary = true;
        writer.finalize().map_err(|error| {
            format!(
                "Could not finalize the screen recording: {error}. The partial file is at {}",
                self.temporary.display()
            )
        })?;
        // Label the audio tracks (titles, disposition, persisted
        // routing) with the same stream-copy pass replay clips get.
        // The recording itself is already complete: if labelling
        // fails, publish the unlabelled file and log why, instead of
        // losing a finished recording over metadata.
        let parent = self.temporary.parent().unwrap_or_else(|| Path::new("."));
        let ready = crate::clip::unique_temp_path(parent, "screen_recording", "ready");
        let labelled = match crate::clip::apply_clip_metadata(&self.temporary, &ready, None, routing, 3) {
            Ok(()) => Some(ready.clone()),
            Err(error) => {
                eprintln!(
                    "screen recording saved without audio track labels: {}",
                    error.detail
                );
                None
            }
        };
        // Same robust publish as replay clips: rename retries, then a
        // copy fallback; on failure the temporary stays and the error
        // names its path.
        let source = labelled.as_deref().unwrap_or(&self.temporary);
        let published = crate::clip::publish_file(source, &self.output).map_err(|failure| {
            format!(
                "Could not move the screen recording into the library: {}. The MP4 is at {}",
                failure.detail,
                source.display()
            )
        })?;
        if labelled.is_some() {
            let _ = fs::remove_file(&self.temporary);
        }
        Ok(SavedRecording {
            path: published,
            interruption,
        })
    }
}

impl Drop for RecordingFile {
    fn drop(&mut self) {
        if !self.keep_temporary {
            let _ = fs::remove_file(&self.temporary);
        }
    }
}
