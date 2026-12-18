//! Decides when capture should follow focus to another listed game.
//!
//! Pure pid-level state machine, kept platform-independent so its tests
//! run anywhere: the platform layer enumerates running listed games and
//! the foreground window, this module decides which pid capture should
//! prefer this poll.
//!
//! Rules:
//! - A different listed game in the foreground becomes the target only
//!   after [`SWITCH_POLLS`] consecutive polls, so a quick alt-tab through
//!   another game never restarts the buffer.
//! - Focus on anything that is not a listed game (Discord, a browser,
//!   the desktop) keeps the current target while it keeps running.
//! - A switch never lands mid-save; it is deferred until the save ends.
//! - No current target (or it closed) yields no preference: selection
//!   falls back to the focused game / best window as before.

/// Consecutive polls of sustained focus before capture switches games
/// (~4 s at the supervisor's 2 s poll).
pub const SWITCH_POLLS: u32 = 2;

#[derive(Debug, Default)]
pub struct FocusFollow {
    candidate: Option<u32>,
    streak: u32,
}

impl FocusFollow {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget any pending switch (config reload, clipper toggled).
    pub fn reset(&mut self) {
        self.candidate = None;
        self.streak = 0;
    }

    /// The pid capture should prefer this poll, or `None` for no
    /// preference (nothing attached, or the attached game closed).
    pub fn observe(
        &mut self,
        current: Option<u32>,
        running: &[u32],
        foreground: Option<u32>,
        saving: bool,
    ) -> Option<u32> {
        let Some(current) = current.filter(|pid| running.contains(pid)) else {
            self.reset();
            return None;
        };
        match foreground {
            Some(pid) if pid != current && running.contains(&pid) => {
                if self.candidate == Some(pid) {
                    self.streak += 1;
                } else {
                    self.candidate = Some(pid);
                    self.streak = 1;
                }
                if self.streak >= SWITCH_POLLS && !saving {
                    self.reset();
                    Some(pid)
                } else {
                    Some(current)
                }
            }
            _ => {
                self.reset();
                Some(current)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_after_sustained_focus() {
        let mut follow = FocusFollow::new();
        // First poll on the other game only starts the streak.
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(2), false), Some(1));
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(2), false), Some(2));
        // Now attached to 2; staying focused keeps it without flapping.
        assert_eq!(follow.observe(Some(2), &[1, 2], Some(2), false), Some(2));
    }

    #[test]
    fn alt_tab_to_a_non_game_keeps_the_target() {
        let mut follow = FocusFollow::new();
        // Discord (pid 99, not a listed game) in front: keep game 1.
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(99), false), Some(1));
        assert_eq!(follow.observe(Some(1), &[1, 2], None, false), Some(1));
        // A brief pass through game 2 then back to Discord resets the
        // streak, so returning to 2 starts counting from zero.
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(2), false), Some(1));
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(99), false), Some(1));
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(2), false), Some(1));
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(2), false), Some(2));
    }

    #[test]
    fn closed_target_yields_no_preference() {
        let mut follow = FocusFollow::new();
        // Current game closed: selection falls back to what is running.
        assert_eq!(follow.observe(Some(1), &[2], Some(2), false), None);
        assert_eq!(follow.observe(Some(1), &[2], None, false), None);
        // Nothing attached yet: also no preference.
        assert_eq!(follow.observe(None, &[2], Some(2), false), None);
    }

    #[test]
    fn single_game_never_switches() {
        let mut follow = FocusFollow::new();
        for _ in 0..5 {
            assert_eq!(follow.observe(Some(1), &[1], Some(1), false), Some(1));
        }
    }

    #[test]
    fn saving_defers_the_switch_until_the_save_ends() {
        let mut follow = FocusFollow::new();
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(2), true), Some(1));
        // Streak is satisfied but the save is still running: hold.
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(2), true), Some(1));
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(2), true), Some(1));
        // Save finished with game 2 still focused: switch now.
        assert_eq!(follow.observe(Some(1), &[1, 2], Some(2), false), Some(2));
    }

    #[test]
    fn changing_candidate_restarts_the_streak() {
        let mut follow = FocusFollow::new();
        assert_eq!(follow.observe(Some(1), &[1, 2, 3], Some(2), false), Some(1));
        assert_eq!(follow.observe(Some(1), &[1, 2, 3], Some(3), false), Some(1));
        assert_eq!(follow.observe(Some(1), &[1, 2, 3], Some(3), false), Some(3));
    }
}
