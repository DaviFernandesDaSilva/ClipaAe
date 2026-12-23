//! Bounded, multi-track replay history of already compressed packets.
//! Payload ownership is shared with saves; a pending save cannot escape the memory budget.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const STREAMS: usize = 4; // H.264 video, game AAC, chat AAC, microphone AAC
const MAX_PACKETS: usize = 131_072;

#[derive(Debug, Clone, Copy)]
pub struct PacketInfo {
    pub stream: usize,
    pub pts: i64,
    pub dts: i64,
    pub duration: i64,
    pub keyframe: bool,
}

#[derive(Debug)]
pub struct Payload {
    bytes: Box<[u8]>,
    live_bytes: Arc<AtomicUsize>,
}

impl Payload {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl Drop for Payload {
    fn drop(&mut self) {
        self.live_bytes.fetch_sub(self.bytes.len(), Ordering::Relaxed);
    }
}

#[derive(Debug, Clone)]
pub struct Packet {
    pub info: PacketInfo,
    pub data: Arc<Payload>,
}

/// Observed video keyframe spacing for one capture session. Rare
/// keyframes (some hardware encoders ignore the requested spacing)
/// are what force a save to start far before the requested cutoff,
/// so the numbers ride along with every snapshot for the save log
/// and the diagnostics zip.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyframeStats {
    pub count: u64,
    pub last_interval: Option<Duration>,
    pub max_interval: Option<Duration>,
}

#[derive(Debug)]
pub struct Snapshot {
    /// Each stream stays in decode order. Exporters must preserve PTS/DTS offsets.
    pub streams: [Vec<Packet>; STREAMS],
    pub start: i64,
    pub end: i64,
    /// The start the user asked for (end minus the configured clip
    /// length). `start` can sit far before it when the encoder
    /// emits keyframes rarely, because a stream-copy cut can only
    /// begin on a keyframe.
    pub requested_start: i64,
    pub keyframes: KeyframeStats,
}

impl Snapshot {
    pub fn duration(&self) -> Duration {
        Duration::from_nanos(self.end.saturating_sub(self.start).max(0) as u64 * 100)
    }
    /// How much earlier than requested the snapshot had to start.
    pub fn excess(&self) -> Duration {
        Duration::from_nanos(self.requested_start.saturating_sub(self.start).max(0) as u64 * 100)
    }
    /// The clip length the user configured, as seen by this snapshot.
    pub fn requested_duration(&self) -> Duration {
        Duration::from_nanos(self.end.saturating_sub(self.requested_start).max(0) as u64 * 100)
    }
}

#[derive(Clone, Copy)]
struct Keyframe {
    pts: i64,
    dts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushResult {
    Stored,
    WaitingForKeyframe,
    MemoryLimited,
    Invalid,
}


/// Friendly encoder name inferred from the DXGI adapter vendor id.
/// The SinkWriter picks the actual transform internally; the vendor is
/// the honest proxy the UI labels with the GPU brand.
pub fn encoder_display_name(vendor_id: u32) -> &'static str {
    match vendor_id {
        0x10de => "NVENC (placa NVIDIA)",
        0x1002 => "AMF (placa AMD)",
        0x8086 => "QSV (placa Intel)",
        0 => "Software (Microsoft H.264)",
        _ => "Hardware (placa desconhecida)",
    }
}

/// Moving-window encoded-bitrate meter (5 s). `bps` stays `None` until
/// at least a second of data exists, so the UI can show "—" instead of
/// a fake 0 Mbps at session start.
pub struct BitrateWindow {
    entries: std::collections::VecDeque<(std::time::Instant, u64)>,
    first: Option<std::time::Instant>,
}

impl Default for BitrateWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl BitrateWindow {
    const WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

    pub fn new() -> Self {
        Self { entries: std::collections::VecDeque::new(), first: None }
    }

    pub fn record(&mut self, bytes: u64, now: std::time::Instant) {
        if self.first.is_none() {
            self.first = Some(now);
        }
        self.entries.push_back((now, bytes));
        self.prune(now);
    }

    pub fn bps(&mut self, now: std::time::Instant) -> Option<u64> {
        self.prune(now);
        let first = self.first?;
        let span = now.duration_since(first).min(Self::WINDOW);
        if span < std::time::Duration::from_secs(1) {
            return None;
        }
        let bytes: u64 = self.entries.iter().map(|(_, b)| *b).sum();
        Some((bytes as f64 * 8.0 / span.as_secs_f64()) as u64)
    }

    fn prune(&mut self, now: std::time::Instant) {
        while let Some((t, _)) = self.entries.front() {
            if now.duration_since(*t) > Self::WINDOW {
                self.entries.pop_front();
            } else {
                break;
            }
        }
    }
}

pub struct RingBuffer {
    window: i64,
    max_bytes: usize,
    live_bytes: Arc<AtomicUsize>,
    streams: [VecDeque<Packet>; STREAMS],
    keys: VecDeque<Keyframe>,
    ends: [Option<i64>; STREAMS],
    count: usize,
    memory_drops: u64,
    memory_evictions: u64,
    keyframes: KeyframeStats,
    last_key_pts: Option<i64>,
}

impl RingBuffer {
    pub fn new(duration: Duration, max_bytes: usize) -> Self {
        Self {
            window: (duration.as_nanos() / 100).min(i64::MAX as u128) as i64,
            max_bytes,
            live_bytes: Arc::new(AtomicUsize::new(0)),
            streams: std::array::from_fn(|_| VecDeque::new()),
            keys: VecDeque::new(),
            ends: [None; STREAMS],
            count: 0,
            memory_drops: 0,
            memory_evictions: 0,
            keyframes: KeyframeStats::default(),
            last_key_pts: None,
        }
    }

    pub fn live_bytes(&self) -> usize {
        self.live_bytes.load(Ordering::Relaxed)
    }
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }
    pub fn memory_drops(&self) -> u64 {
        self.memory_drops
    }
    pub fn memory_evictions(&self) -> u64 {
        self.memory_evictions
    }
    pub fn available_duration(&self) -> Duration {
        let end = self.ends.iter().copied().collect::<Option<Vec<_>>>().and_then(|v| v.into_iter().min());
        let ticks = end.zip(self.keys.front()).map(|(end, key)| end.saturating_sub(key.pts).max(0)).unwrap_or(0);
        Duration::from_nanos(ticks as u64 * 100)
    }

    pub fn clear(&mut self) {
        for stream in &mut self.streams {
            stream.clear();
        }
        self.keys.clear();
        self.ends = [None; STREAMS];
        self.count = 0;
        // Session stats survive a clear (they describe the encoder,
        // not the retained packets), but the next keyframe starts a
        // fresh interval instead of measuring across the gap.
        self.last_key_pts = None;
    }

    /// Change retention without replacing the allocation budget shared with pending saves.
    pub fn set_duration(&mut self, duration: Duration) {
        self.window = (duration.as_nanos() / 100).min(i64::MAX as u128) as i64;
        self.clear();
    }

    fn discard_first_gop(&mut self) {
        self.keys.pop_front();
        if let Some(key) = self.keys.front() {
            for (index, stream) in self.streams.iter_mut().enumerate() {
                while stream.front().is_some_and(
                    |p| {
                        if index == 0 {
                            p.info.dts < key.dts
                        } else {
                            p.info.pts < key.pts
                        }
                    },
                ) {
                    stream.pop_front();
                    self.count -= 1;
                }
            }
        }
    }

    pub fn push(&mut self, info: PacketInfo, data: Vec<u8>) -> PushResult {
        if info.stream >= STREAMS || info.duration <= 0 || data.is_empty() {
            return PushResult::Invalid;
        }
        let video_key = info.stream == 0 && info.keyframe;
        if self.keys.is_empty() && !video_key {
            return PushResult::WaitingForKeyframe;
        }
        if self.keys.front().is_some_and(|key| if info.stream == 0 { info.dts < key.dts } else { info.pts < key.pts }) {
            return PushResult::WaitingForKeyframe;
        }

        // Evict complete GOPs first. If a save owns their payloads, those bytes stay charged.
        while self.keys.len() > 1
            && (self.live_bytes().saturating_add(data.len()) > self.max_bytes || self.count >= MAX_PACKETS)
        {
            self.memory_evictions += 1;
            self.discard_first_gop();
        }
        if self.live_bytes().saturating_add(data.len()) > self.max_bytes || self.count >= MAX_PACKETS {
            self.clear();
            self.memory_drops += 1;
            if !video_key || self.live_bytes().saturating_add(data.len()) > self.max_bytes {
                return PushResult::MemoryLimited;
            }
        }
        self.live_bytes.fetch_add(data.len(), Ordering::Relaxed);
        let payload = Arc::new(Payload { bytes: data.into_boxed_slice(), live_bytes: self.live_bytes.clone() });
        if video_key {
            self.keys.push_back(Keyframe { pts: info.pts, dts: info.dts });
            self.keyframes.count += 1;
            if let Some(previous) = self.last_key_pts {
                let interval =
                    Duration::from_nanos(info.pts.saturating_sub(previous).max(0) as u64 * 100);
                self.keyframes.last_interval = Some(interval);
                self.keyframes.max_interval =
                    Some(self.keyframes.max_interval.map_or(interval, |max| max.max(interval)));
            }
            self.last_key_pts = Some(info.pts);
        }
        self.ends[info.stream] =
            Some(self.ends[info.stream].unwrap_or(i64::MIN).max(info.pts.saturating_add(info.duration)));
        self.streams[info.stream].push_back(Packet { info, data: payload });
        self.count += 1;
        if let Some(end) = self.ends[0] {
            while self.keys.len() > 1 && end.saturating_sub(self.keys[1].pts) >= self.window {
                self.discard_first_gop();
            }
        }
        PushResult::Stored
    }

    /// End at the latest common A/V watermark so an asynchronous encoder cannot expose
    /// a video tail whose audio has not arrived. Keep the keyframe preceding the cutoff.
    pub fn snapshot(&self, duration: Duration) -> Option<Snapshot> {
        let end = self.ends.iter().copied().collect::<Option<Vec<_>>>()?.into_iter().min()?;
        let wanted = (duration.as_nanos() / 100).min(i64::MAX as u128) as i64;
        let cutoff = end.saturating_sub(wanted);
        let key = self.keys.iter().rev().find(|k| k.pts <= cutoff).or_else(|| self.keys.front())?;
        if end <= key.pts {
            return None;
        }
        let streams: [Vec<Packet>; STREAMS] = std::array::from_fn(|index| {
            self.streams[index]
                .iter()
                .filter(|packet| {
                    let start_ok = if index == 0 { packet.info.dts >= key.dts } else { packet.info.pts >= key.pts };
                    // Video must remain a decode-order prefix: reordered B-frames can need
                    // a reference picture whose presentation time lies beyond the watermark.
                    let end_ok = if index == 0 { packet.info.dts < end } else { packet.info.pts < end };
                    start_ok && end_ok
                })
                .cloned()
                .collect()
        });
        if streams.iter().any(Vec::is_empty) || !streams[0].first()?.info.keyframe {
            return None;
        }
        Some(Snapshot { streams, start: key.pts, end, requested_start: cutoff, keyframes: self.keyframes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(stream: usize, ms: i64, key: bool) -> PacketInfo {
        PacketInfo { stream, pts: ms * 10_000, dts: ms * 10_000, duration: 1_000_000, keyframe: key }
    }
    fn feed(buffer: &mut RingBuffer, frames: std::ops::Range<i64>) {
        for i in frames {
            for stream in 0..STREAMS {
                buffer.push(frame(stream, i * 100, i % 10 == 0), vec![1; 10]);
            }
        }
    }


    #[test]
    fn rare_keyframes_report_the_excess_and_the_observed_spacing() {
        // One keyframe at the start, then none for two minutes: the
        // AMD report behind patch 31. A 15 s snapshot has to start
        // at that lone keyframe, and must say by how much it overshot.
        let mut buffer = RingBuffer::new(Duration::from_secs(15), 100_000_000);
        for i in 0..1200 {
            for stream in 0..STREAMS {
                buffer.push(frame(stream, i * 100, i == 0), vec![1; 10]);
            }
        }
        let snapshot = buffer.snapshot(Duration::from_secs(15)).unwrap();
        assert_eq!(snapshot.requested_duration(), Duration::from_secs(15));
        assert!(snapshot.excess() > Duration::from_secs(100), "excess was {:?}", snapshot.excess());
        assert_eq!(snapshot.keyframes.count, 1);
        assert_eq!(snapshot.keyframes.max_interval, None);

        // Regular 1 s keyframes: spacing is measured and the excess
        // stays under one GOP.
        let mut buffer = RingBuffer::new(Duration::from_secs(15), 100_000_000);
        feed(&mut buffer, 0..300);
        let snapshot = buffer.snapshot(Duration::from_secs(15)).unwrap();
        assert_eq!(snapshot.keyframes.last_interval, Some(Duration::from_secs(1)));
        assert_eq!(snapshot.keyframes.max_interval, Some(Duration::from_secs(1)));
        assert!(snapshot.excess() <= Duration::from_secs(1));
    }

    #[test]
    fn retention_changes_keep_pending_saves_charged_to_the_same_budget() {
        let mut buffer = RingBuffer::new(Duration::from_secs(2), 1000);
        feed(&mut buffer, 0..20);
        let pending = buffer.snapshot(Duration::from_secs(1)).unwrap();
        buffer.set_duration(Duration::from_secs(5));
        let retained = buffer.live_bytes();
        assert!(retained > 0, "An accepted save still owns its compressed payloads");
        feed(&mut buffer, 20..120);
        assert!(buffer.live_bytes() <= 1000, "Changing retention cannot create a second memory budget");
        assert_eq!(pending.streams[0][0].data.bytes(), &[1; 10]);
        let before_release = buffer.live_bytes();
        drop(pending);
        assert_eq!(buffer.live_bytes(), before_release - retained);
    }
    #[test]
    fn history_starts_on_a_keyframe_and_preserves_all_tracks() {
        let mut buffer = RingBuffer::new(Duration::from_secs(2), 100_000);
        feed(&mut buffer, 0..100);
        let snapshot = buffer.snapshot(Duration::from_secs(2)).unwrap();
        assert!(snapshot.streams[0][0].info.keyframe);
        assert!((Duration::from_secs(2)..=Duration::from_secs(3)).contains(&snapshot.duration()));
        for stream in &snapshot.streams {
            assert_eq!(stream.first().unwrap().info.pts, snapshot.start);
        }
    }
    #[test]
    fn snapshot_keeps_bytes_charged_and_memory_pressure_waits_for_a_keyframe() {
        let mut buffer = RingBuffer::new(Duration::from_secs(10), 400);
        feed(&mut buffer, 0..10);
        let snapshot = buffer.snapshot(Duration::from_secs(1)).unwrap();
        assert_eq!(buffer.live_bytes(), 400);
        assert_eq!(buffer.push(frame(0, 1000, true), vec![2; 10]), PushResult::MemoryLimited);
        assert!(buffer.snapshot(Duration::from_secs(1)).is_none());
        assert_eq!(buffer.live_bytes(), 400, "save must retain its payload without escaping the limit");
        drop(snapshot);
        assert_eq!(buffer.live_bytes(), 0);
        assert_eq!(buffer.push(frame(0, 1100, false), vec![2; 10]), PushResult::WaitingForKeyframe);
        feed(&mut buffer, 20..30);
        assert!(buffer.snapshot(Duration::from_secs(1)).is_some());
        assert!(buffer.live_bytes() <= buffer.max_bytes());
    }
    #[test]
    fn delayed_audio_limits_snapshot_end_and_dts_is_preserved() {
        let mut buffer = RingBuffer::new(Duration::from_secs(10), 100_000);
        feed(&mut buffer, 0..10);
        buffer.push(PacketInfo { pts: 10_000_000, dts: 9_000_000, ..frame(0, 1000, true) }, vec![1; 10]);
        let snapshot = buffer.snapshot(Duration::from_secs(2)).unwrap();
        assert_eq!(snapshot.end, 10_000_000);
        assert_eq!(
            snapshot.streams[0].len(),
            11,
            "retain references within the decode watermark even if their PTS is later"
        );
        assert_eq!(snapshot.streams[0].last().unwrap().info.dts, 9_000_000);
        assert_eq!(buffer.streams[0].back().unwrap().info.dts, 9_000_000);
    }
    #[test]
    fn invalid_oversized_and_non_key_packets_cannot_create_unbounded_history() {
        let mut buffer = RingBuffer::new(Duration::from_secs(10), 10);
        assert_eq!(buffer.push(frame(4, 0, true), vec![1]), PushResult::Invalid);
        assert_eq!(buffer.push(frame(0, 0, false), vec![1]), PushResult::WaitingForKeyframe);
        assert_eq!(buffer.push(frame(0, 0, true), vec![1; 11]), PushResult::MemoryLimited);
        assert_eq!(buffer.live_bytes(), 0);
    }

    #[test]
    fn budget_trimming_shortens_history_only_at_decodable_boundaries() {
        let mut buffer = RingBuffer::new(Duration::from_secs(120), 800);
        feed(&mut buffer, 0..100);
        let snapshot = buffer.snapshot(Duration::from_secs(120)).unwrap();
        assert!(snapshot.streams[0][0].info.keyframe);
        assert!(snapshot.duration() < Duration::from_secs(120));
        assert!(buffer.memory_evictions() > 0);
        assert_eq!(buffer.memory_drops(), 0);
        assert!(buffer.live_bytes() <= 800);
    }

    #[test]
    fn resize_clear_preserves_pending_save_and_its_budget_charge() {
        let mut buffer = RingBuffer::new(Duration::from_secs(2), 1000);
        feed(&mut buffer, 0..10);
        let old_save = buffer.snapshot(Duration::from_secs(1)).unwrap();
        buffer.clear();
        assert_eq!(buffer.live_bytes(), 400);
        feed(&mut buffer, 0..10); // timestamps can restart for a new size epoch
        assert_eq!(buffer.live_bytes(), 800);
        assert_eq!(old_save.streams[0][0].data.bytes(), &[1; 10]);
        drop(old_save);
        assert_eq!(buffer.live_bytes(), 400);
    }

    #[test]
    fn reordered_video_keeps_future_reference_frames_and_negative_dts() {
        let mut buffer = RingBuffer::new(Duration::from_secs(2), 10_000);
        for (pts, dts, keyframe) in [(0, -200, true), (900, -100, false), (100, 0, false), (200, 100, false)] {
            buffer.push(PacketInfo { pts: pts * 10_000, dts: dts * 10_000, ..frame(0, 0, keyframe) }, vec![1]);
        }
        for i in 0..8 {
            for stream in 1..STREAMS {
                buffer.push(frame(stream, i * 100, false), vec![1]);
            }
        }
        let snapshot = buffer.snapshot(Duration::from_secs(2)).unwrap();
        assert_eq!(snapshot.end, 8_000_000);
        assert_eq!(snapshot.streams[0].len(), 4);
        assert_eq!(snapshot.streams[0][0].info.dts, -2_000_000);
        assert_eq!(
            snapshot.streams[0][1].info.pts, 9_000_000,
            "keep the future reference needed by the following B-frames"
        );
    }

    #[test]
    fn encoder_name_by_vendor() {
        assert_eq!(encoder_display_name(0x10de), "NVENC (placa NVIDIA)");
        assert_eq!(encoder_display_name(0x1002), "AMF (placa AMD)");
        assert_eq!(encoder_display_name(0x8086), "QSV (placa Intel)");
        assert_eq!(encoder_display_name(0), "Software (Microsoft H.264)");
        assert_eq!(encoder_display_name(0x1234), "Hardware (placa desconhecida)");
    }

    #[test]
    fn bitrate_window_needs_a_second_of_data() {
        let mut w = BitrateWindow::new();
        let t0 = std::time::Instant::now();
        w.record(1_000_000, t0);
        assert_eq!(w.bps(t0), None);
        w.record(3_000_000, t0 + std::time::Duration::from_secs(2));
        assert_eq!(w.bps(t0 + std::time::Duration::from_secs(2)), Some(16_000_000));
    }

    #[test]
    fn bitrate_window_expires_old_bytes() {
        let mut w = BitrateWindow::new();
        let t0 = std::time::Instant::now();
        w.record(10_000_000, t0);
        w.record(1_000_000, t0 + std::time::Duration::from_secs(10));
        // Only the last 5 s count: 1 MB over the 5 s window span ending at t0+10.
        assert_eq!(w.bps(t0 + std::time::Duration::from_secs(10)), Some(1_600_000));
    }
}
