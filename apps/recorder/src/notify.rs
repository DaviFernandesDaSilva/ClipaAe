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
    /// A replay clip finished saving. `game` is the pretty name of the
    /// game the session was capturing (game mode); `None` falls back to
    /// naming the file.
    ClipSaved { path: PathBuf, game: Option<String> },
    ClipFailed(String),
    RecordingSaved(PathBuf),
    RecordingFailed(String),
    /// A clip was requested while no capture session was running. Not a
    /// save, but announced through the same channel so the failure reads
    /// exactly like every other save outcome (balloon, sound, overlay).
    NoGame,
    /// A capture session just started for a game (pretty game name), so
    /// the user knows the hotkey is armed. Announced through the same
    /// channel and gates as a finished save.
    RecordingStarted(String),
    /// A clip was requested with an unlisted game in focus and the game
    /// was added automatically (pretty game name). Recording has only
    /// just begun, so the notice tells the user to clip again in a bit
    /// instead of pretending the press saved anything.
    GameAutoAdded(String),
}

impl SaveOutcome {
    pub fn is_success(&self) -> bool {
        matches!(
            self,
            SaveOutcome::ClipSaved { .. }
                | SaveOutcome::RecordingSaved(_)
                | SaveOutcome::RecordingStarted(_)
                | SaveOutcome::GameAutoAdded(_)
        )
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
        SaveOutcome::ClipSaved { path, game } => (
            if pt { "Clip salvo" } else { "Clip saved" }.into(),
            clip_saved_body(path, game, pt),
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
        SaveOutcome::RecordingStarted(game) => recording_started_text(game, language),
        SaveOutcome::GameAutoAdded(game) => game_auto_added_text(game, language),
    }
}

/// Title and body for the "recording just started for this game" notice.
pub fn recording_started_text(game: &str, language: Language) -> (String, String) {
    if language.is_pt_br() {
        (
            format!("ClipaAe gravando — {game}"),
            "Aperta o atalho pra salvar o clip.".into(),
        )
    } else {
        (
            format!("ClipaAe recording — {game}"),
            "Press the hotkey to save the clip.".into(),
        )
    }
}

/// Title and body for the "unlisted game added by a clip press" notice.
/// Honest about timing: recording only just started, so this press saved
/// nothing and the next one will.
pub fn game_auto_added_text(game: &str, language: Language) -> (String, String) {
    if language.is_pt_br() {
        (
            format!("{game} adicionado"),
            "O ClipaAe começou a gravar agora — aperta o atalho de novo daqui a pouco pra salvar o clip".into(),
        )
    } else {
        (
            format!("{game} added"),
            "ClipaAe just started recording — press the hotkey again in a bit to save the clip".into(),
        )
    }
}

/// Title and body for the on-screen overlay notice. Saved clips carry the
/// product name in the title; the recording-started and auto-added titles
/// already name the game (and ClipaAe where it matters), and failures keep
/// the plain wording so the problem reads first.
pub fn overlay_text(outcome: &SaveOutcome, language: Language) -> (String, String) {
    let pt = language.is_pt_br();
    match outcome {
        SaveOutcome::ClipSaved { path, game } => (
            if pt { "Clip salvo no ClipaAe!" } else { "Clip saved in ClipaAe!" }.into(),
            clip_saved_body(path, game, pt),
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

/// Body for a saved clip: in game mode it names the game that was
/// clipped ("Brawlhalla foi salvo!"); without a game it falls back to
/// the file name, as before.
fn clip_saved_body(path: &Path, game: &Option<String>, pt: bool) -> String {
    match game {
        Some(game) if !game.trim().is_empty() => {
            if pt {
                format!("{game} foi salvo!")
            } else {
                format!("{game} was saved!")
            }
        }
        _ => file_label(path),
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
        let clip = SaveOutcome::ClipSaved { path: PathBuf::from("Videos").join("ClipaAe").join("clip.mp4"), game: None };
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
    fn saved_clip_body_names_the_game_when_the_session_had_one() {
        let clip = SaveOutcome::ClipSaved {
            path: PathBuf::from("ClipaAe_Brawlhalla_18_48.mp4"),
            game: Some("Brawlhalla".into()),
        };
        assert_eq!(
            notification_text(&clip, Language::PtBr),
            ("Clip salvo".into(), "Brawlhalla foi salvo!".into())
        );
        assert_eq!(
            notification_text(&clip, Language::En),
            ("Clip saved".into(), "Brawlhalla was saved!".into())
        );
        // The overlay keeps the product-name title and swaps only the body.
        assert_eq!(
            overlay_text(&clip, Language::PtBr),
            ("Clip salvo no ClipaAe!".into(), "Brawlhalla foi salvo!".into())
        );
        assert_eq!(
            overlay_text(&clip, Language::En),
            ("Clip saved in ClipaAe!".into(), "Brawlhalla was saved!".into())
        );
    }

    #[test]
    fn saved_clip_body_falls_back_to_the_file_without_a_game() {
        for game in [None, Some(String::new()), Some("   ".into())] {
            let clip = SaveOutcome::ClipSaved { path: PathBuf::from("clip.mp4"), game };
            assert_eq!(notification_text(&clip, Language::PtBr).1, "clip.mp4");
            assert_eq!(overlay_text(&clip, Language::En).1, "clip.mp4");
        }
    }

    #[test]
    fn overlay_success_titles_carry_the_product_name() {
        let clip = SaveOutcome::ClipSaved { path: PathBuf::from("clip.mp4"), game: None };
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
    fn recording_started_notice_names_the_game_in_both_languages() {
        let outcome = SaveOutcome::RecordingStarted("Elden Ring".into());
        assert!(outcome.is_success());
        assert_eq!(
            notification_text(&outcome, Language::PtBr),
            (
                "ClipaAe gravando — Elden Ring".into(),
                "Aperta o atalho pra salvar o clip.".into()
            )
        );
        assert_eq!(
            notification_text(&outcome, Language::En),
            (
                "ClipaAe recording — Elden Ring".into(),
                "Press the hotkey to save the clip.".into()
            )
        );
        // The overlay title already carries the product name, so it
        // matches the balloon instead of stacking a second suffix.
        assert_eq!(
            overlay_text(&outcome, Language::PtBr),
            notification_text(&outcome, Language::PtBr)
        );
        assert_eq!(
            overlay_text(&outcome, Language::En),
            notification_text(&outcome, Language::En)
        );
    }

    #[test]
    fn game_auto_added_notice_is_honest_about_the_first_press() {
        let outcome = SaveOutcome::GameAutoAdded("Hollow Knight: Silksong".into());
        assert!(outcome.is_success());
        assert_eq!(
            notification_text(&outcome, Language::PtBr),
            (
                "Hollow Knight: Silksong adicionado".into(),
                "O ClipaAe começou a gravar agora — aperta o atalho de novo daqui a pouco pra salvar o clip".into()
            )
        );
        assert_eq!(
            notification_text(&outcome, Language::En),
            (
                "Hollow Knight: Silksong added".into(),
                "ClipaAe just started recording — press the hotkey again in a bit to save the clip".into()
            )
        );
        assert_eq!(
            overlay_text(&outcome, Language::PtBr),
            notification_text(&outcome, Language::PtBr)
        );
        assert_eq!(
            overlay_text(&outcome, Language::En),
            notification_text(&outcome, Language::En)
        );
    }

    #[test]
    fn session_notices_never_call_the_recording_state_a_buffer() {
        // Davi's wording rule: user-facing strings say ClipaAe is
        // recording, never that a "buffer" is doing something.
        for outcome in [
            SaveOutcome::RecordingStarted("Elden Ring".into()),
            SaveOutcome::GameAutoAdded("Elden Ring".into()),
        ] {
            for language in [Language::PtBr, Language::En] {
                let (title, body) = notification_text(&outcome, language);
                assert!(!title.to_lowercase().contains("buffer"), "{title}");
                assert!(!body.to_lowercase().contains("buffer"), "{body}");
            }
        }
    }

    #[test]
    fn pt_br_titles_are_localized() {
        let clip = SaveOutcome::ClipSaved { path: PathBuf::from("clip.mp4"), game: None };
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
