//! Short confirmation sounds for finished saves.
//!
//! The tray balloon can be suppressed by Windows (quiet time, notification
//! settings, exclusive-fullscreen games), so a finished save also plays a
//! brief synthesized sound: a two-click camera shutter for success, a low
//! blip for failure. The WAV is built in memory once and played with
//! PlaySound; no audio assets ship with the recorder.

use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const SAMPLE_RATE: u32 = 22_050;

/// Play the confirmation sound for a finished save. Fire-and-forget: the
/// cached WAV stays alive for the async playback, and a new sound simply
/// replaces one still playing.
pub fn play_save_sound(success: bool) {
    let wav = if success { shutter_wav() } else { failure_wav() };
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(wav.as_ptr().cast::<u16>()),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

fn shutter_wav() -> &'static [u8] {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    WAV.get_or_init(|| {
        let mut samples = vec![0.0f32; ms(170)];
        click(&mut samples, 0, 1.4, 0x9E37_79B9);
        click(&mut samples, ms(65), 1.15, 0x85EB_CA6B);
        wav_bytes(&samples)
    })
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

/// One shutter click: a short smoothed-noise burst with a fast decay.
fn click(samples: &mut [f32], start: usize, gain: f32, seed: u32) {
    let mut state = seed;
    let mut smoothed = 0.0f32;
    for i in 0..ms(28) {
        let Some(sample) = samples.get_mut(start + i) else { break };
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let noise = (state as i32 as f32) / i32::MAX as f32;
        smoothed += 0.35 * (noise - smoothed);
        let decay = (-(i as f32) / ms(7) as f32).exp();
        *sample += gain * smoothed * decay;
    }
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

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0f32, |acc, s| acc.max(s.abs()))
    }

    #[test]
    fn shutter_wav_is_a_valid_pcm_image_with_two_clicks() {
        let wav = shutter_wav();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + ms(170) * 2);
        let samples: Vec<f32> = wav[44..]
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / i16::MAX as f32)
            .collect();
        assert!(peak(&samples[..ms(40)]) > 0.2, "first click audible");
        assert!(peak(&samples[ms(60)..ms(110)]) > 0.2, "second click audible");
        assert!(peak(&samples[ms(130)..]) < 0.05, "tail is quiet");
    }

    #[test]
    fn failure_wav_is_a_valid_pcm_image() {
        let wav = failure_wav();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(wav.len(), 44 + ms(220) * 2);
    }
}
