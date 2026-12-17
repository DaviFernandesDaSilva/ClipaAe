//! Save outcomes worth announcing, and how each one reads as a system notification.
//!
//! The recorder owns save completion on every platform, so outcomes are reported
//! here and the platform layer decides how (or whether) to announce them. Windows
//! announces from the tray icon; other platforms report no notification capability
//! yet, so their outcomes are simply dropped.
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A clip or recording save that reached a final state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    ClipSaved(PathBuf),
    ClipFailed(String),
    RecordingSaved(PathBuf),
    RecordingFailed(String),
}

impl SaveOutcome {
    pub fn is_success(&self) -> bool {
        matches!(self, SaveOutcome::ClipSaved(_) | SaveOutcome::RecordingSaved(_))
    }
}

/// Receives every finished save. Called on save-worker threads; implementations
/// must not block capture, so they only queue the outcome for the UI loop.
pub type SaveNotifier = Arc<dyn Fn(SaveOutcome) + Send + Sync>;

/// A notifier that drops outcomes, for sessions without a notification surface.
pub fn noop_notifier() -> SaveNotifier {
    Arc::new(|_| {})
}

/// Title and body for a system notification about a finished save.
pub fn notification_text(outcome: &SaveOutcome) -> (String, String) {
    match outcome {
        SaveOutcome::ClipSaved(path) => ("Clip saved".into(), file_label(path)),
        SaveOutcome::RecordingSaved(path) => ("Recording saved".into(), file_label(path)),
        SaveOutcome::ClipFailed(error) => ("Clip failed to save".into(), truncate(error)),
        SaveOutcome::RecordingFailed(error) => ("Recording failed to save".into(), truncate(error)),
    }
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Notification bodies are short; keep the first line of an error, bounded.
fn truncate(error: &str) -> String {
    let first_line = error.lines().next().unwrap_or_default().trim();
    const MAX_CHARS: usize = 180;
    if first_line.chars().count() <= MAX_CHARS {
        return first_line.to_string();
    }
    let mut shortened: String = first_line.chars().take(MAX_CHARS - 1).collect();
    shortened.push('…');
    shortened
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_outcomes_name_the_file() {
        let clip = SaveOutcome::ClipSaved(PathBuf::from("Videos").join("Encore").join("clip.mp4"));
        assert_eq!(
            notification_text(&clip),
            ("Clip saved".into(), "clip.mp4".into())
        );
        let recording =
            SaveOutcome::RecordingSaved(PathBuf::from("Videos").join("Encore").join("rec.mp4"));
        assert_eq!(
            notification_text(&recording),
            ("Recording saved".into(), "rec.mp4".into())
        );
    }

    #[test]
    fn failed_outcomes_keep_the_first_error_line_bounded() {
        let failed = SaveOutcome::ClipFailed("disk full\nwhile writing segment 3".into());
        assert_eq!(
            notification_text(&failed),
            ("Clip failed to save".into(), "disk full".into())
        );
        let long = SaveOutcome::RecordingFailed("x".repeat(400));
        let (_, body) = notification_text(&long);
        assert_eq!(body.chars().count(), 180);
        assert!(body.ends_with('…'));
    }
}
