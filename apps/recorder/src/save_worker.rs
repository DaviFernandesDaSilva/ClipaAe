//! One save worker plus one pending job; capture never waits for disk/FFmpeg.
use crate::encoder::{self, MfGpu, ReplaySnapshot};
use crate::notify::{SaveNotifier, SaveOutcome};
use encore_common::ipc::{RecorderState, RecorderStatus};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

struct SaveJob {
    snapshot: ReplaySnapshot,
    dir: PathBuf,
    name: String,
    /// Pretty name of the game this session is capturing, carried into
    /// the saved-clip notice so it can name the game that was clipped.
    game: Option<String>,
}

pub struct SaveWorker {
    sender: Option<SyncSender<SaveJob>>,
    pending: Arc<AtomicUsize>,
    status: Arc<Mutex<RecorderStatus>>,
    game: Option<String>,
    notifier: SaveNotifier,
    thread: Option<JoinHandle<()>>,
}

impl SaveWorker {
    pub fn new(
        gpu: Arc<MfGpu>,
        game: Option<String>,
        routing: encore_common::diagnostics::AudioRoutingInfo,
        status: Arc<Mutex<RecorderStatus>>,
        notifier: SaveNotifier,
    ) -> Self {
        Self::with_executor(status, notifier, game.clone(), move |snapshot, output| {
            let _gpu_lifetime = &gpu;
            crate::clip::save_replay(snapshot, output, game.as_deref(), &routing)
        })
    }

    fn with_executor(
        status: Arc<Mutex<RecorderStatus>>,
        notifier: SaveNotifier,
        game: Option<String>,
        execute: impl Fn(ReplaySnapshot, &Path) -> Result<crate::clip::SavedReplay, crate::clip::SaveReplayFailure> + Send + 'static,
    ) -> Self {
        let submit_notifier = notifier.clone();
        let (sender, receiver) = mpsc::sync_channel::<SaveJob>(1);
        let pending = Arc::new(AtomicUsize::new(0));
        let thread_pending = pending.clone();
        let thread_status = status.clone();
        let thread = thread::spawn(move || {
            encoder::ensure_com_mta();
            while let Ok(job) = receiver.recv() {
                // Allocate the file name here, at execution time: allocating at
                // submit time let two rapid saves in the same minute pick the
                // same path before either file was published.
                let output = crate::recorder::unique_clip_path(&job.dir, &job.name);
                let game = job.game.clone();
                let result = execute(job.snapshot, &output);
                thread_pending.fetch_sub(1, Ordering::AcqRel);
                let outcome = {
                    let mut status = thread_status.lock().unwrap();
                    let outcome = match result {
                        Ok(saved) => {
                            println!("Saved RAM replay: {}", saved.path.display());
                            status.last_clip = Some(saved.path.to_string_lossy().into_owned());
                            status.error = None;
                            status.publish_blocked = None;
                            SaveOutcome::ClipSaved { path: saved.path, game, oversize: saved.oversize }
                        }
                        Err(failure) if failure.publish || failure.disk_full => {
                            eprintln!("Saving RAM replay failed: {}", failure.detail);
                            status.error = None;
                            status.publish_blocked = Some(encore_common::ipc::PublishBlockedStatus {
                                path: failure.kept_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                                likely_admin: failure.permission_denied,
                                disk_full: failure.disk_full,
                            });
                            SaveOutcome::PublishBlocked {
                                kept_path: failure.kept_path,
                                likely_admin: failure.permission_denied,
                                disk_full: failure.disk_full,
                            }
                        }
                        Err(failure) => {
                            eprintln!("Saving RAM replay failed: {}", failure.detail);
                            status.error = Some(failure.detail.clone());
                            SaveOutcome::ClipFailed(failure.detail)
                        }
                    };
                    if thread_pending.load(Ordering::Acquire) == 0 {
                        status.state = if status.target.is_some() { RecorderState::Recording } else { RecorderState::Idle };
                    }
                    outcome
                };
                // Publicacao concluida com sucesso: conta o clip na
                // telemetria anonima (so o numero, nada do clip).
                // Fora do lock de status e sem tocar no fluxo de
                // salvamento.
                if matches!(outcome, SaveOutcome::ClipSaved { .. } | SaveOutcome::RecordingSaved(..)) {
                    crate::telemetry::record_clip_saved();
                }
                // Announce only after the status is consistent for readers.
                notifier(outcome);
            }
        });
        Self { sender: Some(sender), pending, status, game, notifier: submit_notifier, thread: Some(thread) }
    }

    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::Acquire)
    }

    pub fn submit(&self, snapshot: ReplaySnapshot, dir: PathBuf, name: String) -> Result<(), String> {
        {
            let mut status = self.status.lock().unwrap();
            self.pending.fetch_add(1, Ordering::AcqRel);
            match self.sender.as_ref().unwrap().try_send(SaveJob { snapshot, dir, name, game: self.game.clone() }) {
                Ok(()) => {
                    status.state = RecorderState::Saving;
                }
                Err(error) => {
                    self.pending.fetch_sub(1, Ordering::AcqRel);
                    return Err(format!(
                        "Replay save queue is busy; wait for the current clips to finish ({})",
                        match error {
                            mpsc::TrySendError::Full(_) => "queue full",
                            mpsc::TrySendError::Disconnected(_) => "worker stopped",
                        }
                    ));
                }
            }
        }
        // Immediate feedback: the press was accepted and the save
        // (trim included) is running. Announced outside the status
        // lock; the notifier only queues, so capture never waits.
        // A rejected press announces nothing here, its error path
        // already reports through the status.
        (self.notifier)(SaveOutcome::ClipSaving { game: self.game.clone() });
        Ok(())
    }
}

impl Drop for SaveWorker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                eprintln!("Replay save worker stopped unexpectedly");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn snapshot() -> ReplaySnapshot {
        ReplaySnapshot {
            packets: encore_encode::Snapshot { streams: std::array::from_fn(|_| Vec::new()), start: 0, end: 1, requested_start: 0, keyframes: Default::default() },
            formats: Vec::new(),
        }
    }

    #[test]
    fn slow_save_has_only_one_pending_job_and_never_blocks_capture_submission() {
        let status = Arc::new(Mutex::new(RecorderStatus {
            state: RecorderState::Recording,
            target: Some("test.exe".into()),
            mode: encore_common::CaptureMode::GameDetection,
            fps: 60,
            height: 1080,
            buffer_secs: 60,
            hotkey: "Alt+S".into(),
            last_clip: None,
            error: None,
            audio_warnings: Default::default(),
            clipper_enabled: None,
            screen_recording: Default::default(),
            perf: None,
            undetected_game: None,
            elevated: false,
            admin_game: None,
            publish_blocked: None,
            config_problem: None,
            storage_problem: None,
            last_capture_error: None,
            detection: None,
            audio_routing: None,
        }));
        let (started_tx, started_rx) = mpsc::channel();
        let (permit_tx, permit_rx) = mpsc::channel();
        let outcomes = Arc::new(Mutex::new(Vec::new()));
        let recorded = outcomes.clone();
        let notifier: SaveNotifier = Arc::new(move |outcome| {
            recorded.lock().unwrap().push(outcome);
        });
        let worker = SaveWorker::with_executor(status.clone(), notifier, Some("Brawlhalla".into()), move |_, output| {
            started_tx.send(()).unwrap();
            permit_rx
                .recv_timeout(Duration::from_secs(3))
                .map(|()| crate::clip::SavedReplay { path: output.to_path_buf(), oversize: None })
                .map_err(|e| crate::clip::SaveReplayFailure {
                    detail: e.to_string(),
                    kept_path: None,
                    permission_denied: false,
                    publish: false,
                    disk_full: false,
                })
        });
        worker.submit(snapshot(), PathBuf::new(), "first".into()).unwrap();
        started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.submit(snapshot(), PathBuf::new(), "second".into()).unwrap();
        let began = Instant::now();
        let rejected = worker.submit(snapshot(), PathBuf::new(), "third".into());
        let elapsed = began.elapsed();
        let pending = worker.pending();
        permit_tx.send(()).unwrap();
        permit_tx.send(()).unwrap();
        drop(worker); // drains both accepted saves
        assert!(rejected.is_err());
        assert!(elapsed < Duration::from_secs(1), "a full save queue must not wait for disk");
        assert_eq!(pending, 2);
        let status = status.lock().unwrap();
        assert_eq!(status.last_clip.as_deref(), Some("second.mp4"));
        assert_eq!(status.state, RecorderState::Recording);
        assert!(status.error.is_none());
        assert_eq!(
            *outcomes.lock().unwrap(),
            vec![
                SaveOutcome::ClipSaving { game: Some("Brawlhalla".into()) },
                SaveOutcome::ClipSaving { game: Some("Brawlhalla".into()) },
                SaveOutcome::ClipSaved { path: PathBuf::from("first.mp4"), game: Some("Brawlhalla".into()), oversize: None },
                SaveOutcome::ClipSaved { path: PathBuf::from("second.mp4"), game: Some("Brawlhalla".into()), oversize: None },
            ],
            "every accepted press announces saving at once, then every finished save announces its outcome in order, naming the session's game"
        );
    }

    #[test]
    fn rapid_saves_with_the_same_name_get_distinct_files() {
        let status = Arc::new(Mutex::new(RecorderStatus {
            state: RecorderState::Recording,
            target: Some("test.exe".into()),
            mode: encore_common::CaptureMode::GameDetection,
            fps: 60,
            height: 1080,
            buffer_secs: 60,
            hotkey: "Alt+S".into(),
            last_clip: None,
            error: None,
            audio_warnings: Default::default(),
            clipper_enabled: None,
            screen_recording: Default::default(),
            perf: None,
            undetected_game: None,
            elevated: false,
            admin_game: None,
            publish_blocked: None,
            config_problem: None,
            storage_problem: None,
            last_capture_error: None,
            detection: None,
            audio_routing: None,
        }));
        let dir = std::env::temp_dir().join(format!("clipaae-save-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let outcomes = Arc::new(Mutex::new(Vec::new()));
        let recorded = outcomes.clone();
        let notifier: SaveNotifier = Arc::new(move |outcome| {
            recorded.lock().unwrap().push(outcome);
        });
        // The executor publishes the file like the real save does.
        let worker = SaveWorker::with_executor(status, notifier, None, |_, output| {
            std::fs::write(output, b"clip")
                .map(|()| crate::clip::SavedReplay { path: output.to_path_buf(), oversize: None })
                .map_err(|e| crate::clip::SaveReplayFailure {
                    detail: e.to_string(),
                    kept_path: None,
                    permission_denied: false,
                    publish: false,
                    disk_full: false,
                })
        });
        worker.submit(snapshot(), dir.clone(), "ClipaAe_Clip_04_26".into()).unwrap();
        // Wait for the first save to publish, then save again in the same
        // "minute": the name must be allocated at execution time.
        let deadline = Instant::now() + Duration::from_secs(3);
        while !outcomes.lock().unwrap().iter().any(|o| matches!(o, SaveOutcome::ClipSaved { .. })) {
            assert!(Instant::now() < deadline, "first save did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        worker.submit(snapshot(), dir.clone(), "ClipaAe_Clip_04_26".into()).unwrap();
        drop(worker);
        assert_eq!(
            *outcomes.lock().unwrap(),
            vec![
                SaveOutcome::ClipSaving { game: None },
                SaveOutcome::ClipSaved { path: dir.join("ClipaAe_Clip_04_26.mp4"), game: None, oversize: None },
                SaveOutcome::ClipSaving { game: None },
                SaveOutcome::ClipSaved { path: dir.join("ClipaAe_Clip_04_26_2.mp4"), game: None, oversize: None },
            ],
            "the second rapid save must get the _2 suffix instead of failing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
