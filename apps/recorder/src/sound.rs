//! Confirmation sounds for finished saves.
//!
//! The tray balloon can be suppressed by Windows (quiet time, notification
//! settings, exclusive-fullscreen games), so a finished save also plays a
//! short sound the user picks in Settings. The choices ship as small WAVs
//! embedded in the recorder and play with PlaySound; a failed save always
//! gets the same low blip, synthesized in memory.

use std::sync::OnceLock;
use encore_common::ClipSound;
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const SAMPLE_RATE: u32 = 22_050;

/// Play the confirmation sound for a finished save. Fire-and-forget: the
/// WAV bytes are static, and a new sound simply replaces one still playing.
pub fn play_save_sound(success: bool, choice: ClipSound) {
    if success {
        play_clip_sound(choice);
    } else {
        play_wav(failure_wav());
    }
}

/// Play one of the selectable clip sounds (also used for Settings previews).
pub fn play_clip_sound(choice: ClipSound) {
    let wav: &[u8] = match choice {
        ClipSound::Default => include_bytes!("../assets/sounds/default.wav"),
        ClipSound::Button => include_bytes!("../assets/sounds/button.wav"),
        ClipSound::Confirmation => include_bytes!("../assets/sounds/confirmation.wav"),
        ClipSound::Tone11 => include_bytes!("../assets/sounds/tone11.wav"),
        ClipSound::Tone33 => include_bytes!("../assets/sounds/tone33.wav"),
        ClipSound::None => return,
    };
    play_wav(wav);
}

fn play_wav(wav: &[u8]) {
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(wav.as_ptr().cast::<u16>()),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

fn failure_wav() -> &'static [u8] {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    WAV.get_or_init(|| {
        let mut samples = vec![0.0f32; ms(220)];
        for (i, sample) in samples.iter_mut().enumerate() {
            let t = i as f32 / SAMPLE_RATE as f32;
            let decay = (-(i as f32) / ms(70) as f32).exp();
            *sample = 0.5 * (2.0 * std::f32::consts::PI * 180.0 * t).sin() * decay;
        }
        wav_bytes(&samples)
    })
}

fn ms(millis: usize) -> usize {
    SAMPLE_RATE as usize * millis / 1000
}

/// Wrap mono f32 samples in a 16-bit PCM WAV image.
fn wav_bytes(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_sounds_are_valid_wav_images() {
        for wav in [
            include_bytes!("../assets/sounds/default.wav").as_slice(),
            include_bytes!("../assets/sounds/button.wav").as_slice(),
            include_bytes!("../assets/sounds/confirmation.wav").as_slice(),
            include_bytes!("../assets/sounds/tone11.wav").as_slice(),
            include_bytes!("../assets/sounds/tone33.wav").as_slice(),
        ] {
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert!(wav.len() > 44, "sound carries samples");
        }
    }

    #[test]
    fn failure_wav_is_a_valid_pcm_image() {
        let wav = failure_wav();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(wav.len(), 44 + ms(220) * 2);
    }
}
