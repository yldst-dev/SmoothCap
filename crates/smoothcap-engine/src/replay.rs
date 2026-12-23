use smoothcap_domain::{EncodedAudioPacket, EncodedVideoPacket};
use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct ReplaySnapshot {
    pub video_packets: Vec<EncodedVideoPacket>,
    pub audio_packets: Vec<EncodedAudioPacket>,
    pub total_bytes: u64,
    pub duration_secs: f32,
}

#[derive(Debug)]
struct GopChunk {
    start_pts_us: u64,
    end_pts_us: u64,
    bytes: u64,
    packets: Vec<EncodedVideoPacket>,
}

pub struct ReplayRingBuffer {
    max_duration_us: u64,
    max_bytes: u64,
    gops: VecDeque<GopChunk>,
    audio: VecDeque<EncodedAudioPacket>,
    video_bytes: u64,
    audio_bytes: u64,
    latest_codec_config: Option<std::sync::Arc<[u8]>>,
}

impl ReplayRingBuffer {
    pub fn new(duration_secs: u32, max_ram_mb: u32) -> Self {
        Self {
            max_duration_us: (duration_secs.clamp(15, 1200) as u64) * 1_000_000,
            max_bytes: (max_ram_mb.max(128) as u64) * 1024 * 1024,
            gops: VecDeque::new(),
            audio: VecDeque::new(),
            video_bytes: 0,
            audio_bytes: 0,
            latest_codec_config: None,
        }
    }

    pub fn reconfigure(&mut self, duration_secs: u32, max_ram_mb: u32) {
        self.max_duration_us = (duration_secs.clamp(15, 1200) as u64) * 1_000_000;
        self.max_bytes = (max_ram_mb.max(128) as u64) * 1024 * 1024;
        self.evict_if_needed();
    }

    pub fn push_video(&mut self, mut packet: EncodedVideoPacket) {
        if let Some(cfg) = &packet.codec_config {
            self.latest_codec_config = Some(cfg.clone());
        } else if packet.is_keyframe {
            packet.codec_config = self.latest_codec_config.clone();
        }

        let pkt_bytes = packet.data.len() as u64;
        if packet.is_keyframe || self.gops.is_empty() {
            if self.gops.is_empty() && !packet.is_keyframe {
                return;
            }
            let chunk = GopChunk {
                start_pts_us: packet.pts_us,
                end_pts_us: packet.pts_us.saturating_add(packet.duration_us),
                bytes: pkt_bytes,
                packets: vec![packet],
            };
            self.gops.push_back(chunk);
        } else if let Some(last) = self.gops.back_mut() {
            last.end_pts_us = last
                .end_pts_us
                .max(packet.pts_us.saturating_add(packet.duration_us));
            last.bytes += pkt_bytes;
            last.packets.push(packet);
        }

        self.video_bytes += pkt_bytes;
        self.evict_if_needed();
    }

    pub fn push_audio(&mut self, packet: EncodedAudioPacket) {
        let pkt_bytes = packet.data.len() as u64;
        self.audio.push_back(packet);
        self.audio_bytes += pkt_bytes;
        self.evict_if_needed();
    }

    pub fn total_bytes(&self) -> u64 {
        self.video_bytes + self.audio_bytes
    }

    pub fn buffered_secs(&self) -> f32 {
        match (self.gops.front(), self.gops.back()) {
            (Some(first), Some(last)) => {
                last.end_pts_us.saturating_sub(first.start_pts_us) as f32 / 1_000_000.0
            }
            _ => 0.0,
        }
    }

    pub fn clear(&mut self) {
        self.gops.clear();
        self.audio.clear();
        self.video_bytes = 0;
        self.audio_bytes = 0;
    }

    pub fn snapshot(&self) -> ReplaySnapshot {
        let Some(first_gop) = self.gops.front() else {
            return ReplaySnapshot {
                video_packets: Vec::new(),
                audio_packets: Vec::new(),
                total_bytes: 0,
                duration_secs: 0.0,
            };
        };

        let base_pts = first_gop.start_pts_us;
        let total_packets: usize = self.gops.iter().map(|g| g.packets.len()).sum();
        let mut video_packets = Vec::with_capacity(total_packets);
        for gop in &self.gops {
            for pkt in &gop.packets {
                let mut rebased = pkt.clone();
                rebased.pts_us = pkt.pts_us.saturating_sub(base_pts);
                rebased.dts_us = pkt.dts_us.saturating_sub(base_pts);
                video_packets.push(rebased);
            }
        }
        if let Some(first) = video_packets.first_mut()
            && first.codec_config.is_none()
        {
            first.codec_config = self.latest_codec_config.clone();
        }

        let audio_packets = self
            .audio
            .iter()
            .filter(|a| a.pts_us >= base_pts)
            .map(|a| {
                let mut rebased = a.clone();
                rebased.pts_us = a.pts_us.saturating_sub(base_pts);
                rebased
            })
            .collect();

        ReplaySnapshot {
            video_packets,
            audio_packets,
            total_bytes: self.total_bytes(),
            duration_secs: self.buffered_secs(),
        }
    }

    fn evict_if_needed(&mut self) {
        while self.gops.len() > 1 {
            let newest_end = self.gops.back().map(|g| g.end_pts_us).unwrap_or(0);
            let oldest_start = self.gops.front().map(|g| g.start_pts_us).unwrap_or(0);
            let duration_exceeded = newest_end.saturating_sub(oldest_start) > self.max_duration_us;
            let bytes_exceeded = self.total_bytes() > self.max_bytes;
            if !duration_exceeded && !bytes_exceeded {
                break;
            }
            if let Some(removed) = self.gops.pop_front() {
                self.video_bytes = self.video_bytes.saturating_sub(removed.bytes);
            }
        }

        if let Some(oldest_video_pts) = self.gops.front().map(|g| g.start_pts_us) {
            while let Some(front_audio) = self.audio.front() {
                if front_audio.pts_us >= oldest_video_pts {
                    break;
                }
                if let Some(removed) = self.audio.pop_front() {
                    self.audio_bytes = self.audio_bytes.saturating_sub(removed.data.len() as u64);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smoothcap_domain::VideoCodec;
    use std::sync::Arc;

    fn fake_video(pts_us: u64, is_keyframe: bool, len: usize) -> EncodedVideoPacket {
        EncodedVideoPacket {
            codec: VideoCodec::Hevc,
            pts_us,
            dts_us: pts_us,
            duration_us: 1_000_000,
            is_keyframe,
            codec_config: None,
            data: Arc::from(vec![0xAB; len]),
        }
    }

    #[test]
    fn evicts_complete_gops_and_starts_snapshot_on_keyframe() {
        let mut ring = ReplayRingBuffer::new(15, 128);
        ring.push_video(fake_video(0, false, 64));
        assert_eq!(ring.total_bytes(), 0);

        for sec in 0..20_u64 {
            ring.push_video(fake_video(sec * 1_000_000, true, 1024));
            ring.push_video(fake_video(sec * 1_000_000 + 500_000, false, 512));
        }

        let snap = ring.snapshot();
        assert!(!snap.video_packets.is_empty());
        assert!(snap.video_packets[0].is_keyframe);
        assert_eq!(snap.video_packets[0].pts_us, 0);
        assert!(snap.duration_secs <= 16.5);
    }
}
