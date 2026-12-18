//! Save outcomes worth announcing, and how each one reads as a system notification.
//!
//! The recorder owns save completion on every platform, so outcomes are reported
//! here and the platform layer decides how (or whether) to announce them. Windows
//! announces from the tray icon; other platforms report no notification capability
//! yet, so their outcomes are simply dropped.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use encore_common::Language;

/// A clip or recording save that reached a final state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    ClipSaved(PathBuf),
    ClipFailed(String),
    RecordingSaved(PathBuf),
    RecordingFailed(String),
    /// A clip was requested while no capture session was running. Not a
    /// save, but announced through the same channel so the failure reads
    /// exactly like every other save outcome (balloon, sound, overlay).
    NoGame,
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
pub fn notification_text(outcome: &SaveOutcome, language: Language) -> (String, String) {
    let pt = language.is_pt_br();
    match outcome {
        SaveOutcome::ClipSaved(path) => (
            if pt { "Clip salvo" } else { "Clip saved" }.into(),
            file_label(path),
        ),
        SaveOutcome::RecordingSaved(path) => (
            if pt { "Gravação salva" } else { "Recording saved" }.into(),
            file_label(path),
        ),
        SaveOutcome::ClipFailed(error) => (
            if pt { "Falha ao salvar o clip" } else { "Clip failed to save" }.into(),
            truncate(error),
        ),
        SaveOutcome::RecordingFailed(error) => (
            if pt { "Falha ao salvar a gravação" } else { "Recording failed to save" }.into(),
            truncate(error),
        ),
        SaveOutcome::NoGame => no_game_text(language),
    }
}

/// Title and body for the on-screen overlay notice. Successes carry the
/// product name; failures keep the plain wording so the problem reads first.
pub fn overlay_text(outcome: &SaveOutcome, language: Language) -> (String, String) {
    let pt = language.is_pt_br();
    match outcome {
        SaveOutcome::ClipSaved(path) => (
            if pt { "Clip salvo no ClipaAe!" } else { "Clip saved in ClipaAe!" }.into(),
            file_label(path),
        ),
        SaveOutcome::RecordingSaved(path) => (
            if pt { "Gravação salva no ClipaAe!" } else { "Recording saved in ClipaAe!" }.into(),
            file_label(path),
        ),
        _ => notification_text(outcome, language),
    }
}

/// Title and body for the "hotkey pressed with nothing recording" notice,
/// so a clip request never fails silently.
pub fn no_game_text(language: Language) -> (String, String) {
    if language.is_pt_br() {
        (
            "Nenhum jogo sendo gravado".into(),
            "Abre um jogo da lista ou adiciona o .exe nas configurações.".into(),
        )
    } else {
        (
            "No game is being recorded".into(),
            "Open a game from your list or add its .exe in Settings.".into(),
        )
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
        let clip = SaveOutcome::ClipSaved(PathBuf::from("Videos").join("ClipaAe").join("clip.mp4"));
        assert_eq!(
            notification_text(&clip, Language::En),
            ("Clip saved".into(), "clip.mp4".into())
        );
        let recording =
            SaveOutcome::RecordingSaved(PathBuf::from("Videos").join("ClipaAe").join("rec.mp4"));
        assert_eq!(
            notification_text(&recording, Language::En),
            ("Recording saved".into(), "rec.mp4".into())
        );
    }

    #[test]
    fn overlay_success_titles_carry_the_product_name() {
        let clip = SaveOutcome::ClipSaved(PathBuf::from("clip.mp4"));
        assert_eq!(overlay_text(&clip, Language::PtBr).0, "Clip salvo no ClipaAe!");
        assert_eq!(overlay_text(&clip, Language::En).0, "Clip saved in ClipaAe!");
        let failed = SaveOutcome::ClipFailed("disk full".into());
        assert_eq!(overlay_text(&failed, Language::PtBr).0, "Falha ao salvar o clip");
    }

    #[test]
    fn no_game_notice_is_localized() {
        assert_eq!(no_game_text(Language::PtBr).0, "Nenhum jogo sendo gravado");
        assert_eq!(no_game_text(Language::En).0, "No game is being recorded");
    }

    #[test]
    fn no_game_outcome_announces_like_a_failure() {
        let outcome = SaveOutcome::NoGame;
        assert!(!outcome.is_success());
        assert_eq!(
            notification_text(&outcome, Language::PtBr),
            no_game_text(Language::PtBr)
        );
        assert_eq!(
            notification_text(&outcome, Language::En),
            no_game_text(Language::En)
        );
        // The overlay keeps the plain failure wording (no product name).
        assert_eq!(
            overlay_text(&outcome, Language::PtBr),
            no_game_text(Language::PtBr)
        );
        assert_eq!(
            overlay_text(&outcome, Language::En),
            no_game_text(Language::En)
        );
    }

    #[test]
    fn pt_br_titles_are_localized() {
        let clip = SaveOutcome::ClipSaved(PathBuf::from("clip.mp4"));
        assert_eq!(notification_text(&clip, Language::PtBr).0, "Clip salvo");
        let failed = SaveOutcome::RecordingFailed("disco cheio".into());
        assert_eq!(notification_text(&failed, Language::PtBr).0, "Falha ao salvar a gravação");
    }

    #[test]
    fn failed_outcomes_keep_the_first_error_line_bounded() {
        let failed = SaveOutcome::ClipFailed("disk full\nwhile writing segment 3".into());
        assert_eq!(
            notification_text(&failed, Language::En),
            ("Clip failed to save".into(), "disk full".into())
        );
        let long = SaveOutcome::RecordingFailed("x".repeat(400));
        let (_, body) = notification_text(&long, Language::En);
        assert_eq!(body.chars().count(), 180);
        assert!(body.ends_with('…'));
    }
}
