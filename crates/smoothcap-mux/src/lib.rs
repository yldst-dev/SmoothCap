use image::{ImageBuffer, Rgba};
use mp4_atom::{
    Any, Atom, Audio, Av01, Av1c, Avc1, Avcc, Codec, Colr, Decode, Dinf, Dref, DrefEntry, Encode,
    Esds, FixedPoint, FourCC, Ftyp, Hdlr, Header, Hvc1, Hvcc, Ipcm, Matrix, Mdat, Mdhd, Mdia, Mehd,
    Mfhd, Minf, Moof, Moov, Mp4a, Mvex, Mvhd, Pasp, PcmC, ReadAtom, ReadFrom, Smhd, Stbl, Stco,
    Stsc, Stsd, Stsz, Stts, Tfdt, Tfhd, Tkhd, Traf, Trak, Trex, Trun, TrunEntry, TrunSamples, Url,
    Visual, Vmhd, WriteTo, esds,
};
use smoothcap_domain::{
    AudioCodec, DomainError, EncodedAudioPacket, EncodedVideoPacket, VideoCodec,
};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

const VIDEO_TIMESCALE: u32 = 1_000_000;
const VIDEO_TRACK_ID: u32 = 1;
const AUDIO_TRACK_BASE_ID: u32 = 2;
const KEYFRAME_SAMPLE_FLAGS: u32 = 0x0200_0000;
const DELTA_SAMPLE_FLAGS: u32 = 0x0101_0000;
const MAX_PREROLL_AUDIO_PER_TRACK: usize = 96;

#[derive(Debug, Clone)]
pub struct AudioTrackConfig {
    pub name: String,
    pub codec: AudioCodec,
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate_bps: u32,
    pub audio_specific_config: Option<Vec<u8>>,
    pub enabled: bool,
    pub alternate_group: u16,
}

#[derive(Debug, Clone)]
pub struct MuxConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_codec: VideoCodec,
    pub audio_tracks: Vec<AudioTrackConfig>,
}

pub struct FragmentedMp4Muxer {
    config: MuxConfig,
    writer: BufWriter<File>,
    init_written: bool,
    mehd_duration_offset: Option<u64>,
    sequence_number: u32,
    pending_video: Vec<EncodedVideoPacket>,
    pending_audio: Vec<Vec<EncodedAudioPacket>>,
    preroll_audio: Vec<Vec<EncodedAudioPacket>>,
    next_audio_tick: Vec<Option<u64>>,
    first_video_dts_us: Option<u64>,
    last_queued_dts_us: Option<u64>,
    fragment_start_pts_us: Option<u64>,
    total_duration_us: u64,
    total_video_frames: u64,
    bytes_written: u64,
    payload_buf: Vec<u8>,
    moof_probe_buf: Vec<u8>,
    moof_bytes_buf: Vec<u8>,
}

impl FragmentedMp4Muxer {
    pub fn create(path: &Path, config: MuxConfig) -> Result<Self, DomainError> {
        let file = File::create(path).map_err(|e| DomainError::Engine(e.to_string()))?;
        let track_count = config.audio_tracks.len();
        Ok(Self {
            config,
            writer: BufWriter::with_capacity(512 * 1024, file),
            init_written: false,
            mehd_duration_offset: None,
            sequence_number: 1,
            pending_video: Vec::with_capacity(256),
            pending_audio: (0..track_count).map(|_| Vec::with_capacity(64)).collect(),
            preroll_audio: (0..track_count).map(|_| Vec::with_capacity(64)).collect(),
            next_audio_tick: vec![None; track_count],
            first_video_dts_us: None,
            last_queued_dts_us: None,
            fragment_start_pts_us: None,
            total_duration_us: 0,
            total_video_frames: 0,
            bytes_written: 0,
            payload_buf: Vec::with_capacity(512 * 1024),
            moof_probe_buf: Vec::with_capacity(4096),
            moof_bytes_buf: Vec::with_capacity(4096),
        })
    }

    pub fn write_video(&mut self, mut packet: EncodedVideoPacket) -> Result<(), DomainError> {
        if !self.init_written {
            if !packet.is_keyframe {
                return Ok(());
            }
            self.write_init_segment(packet.codec_config.as_deref())?;
            self.init_written = true;
            self.first_video_dts_us = Some(packet.dts_us);
            self.promote_preroll_audio(packet.dts_us);
        }

        let base = self.first_video_dts_us.unwrap_or(0);
        let mut rebased_dts = packet.dts_us.saturating_sub(base);
        let cts_delta = packet.pts_us as i64 - packet.dts_us as i64;
        if let Some(prev_dts) = self.last_queued_dts_us
            && rebased_dts <= prev_dts
        {
            rebased_dts = prev_dts.saturating_add(1);
        }
        packet.dts_us = rebased_dts;
        packet.pts_us = (rebased_dts as i64 + cts_delta).max(0) as u64;
        self.last_queued_dts_us = Some(rebased_dts);

        let should_flush = !self.pending_video.is_empty()
            && (packet.is_keyframe
                || self
                    .fragment_start_pts_us
                    .is_some_and(|start| packet.dts_us.saturating_sub(start) >= 1_000_000));

        if should_flush {
            self.flush_fragment(Some(packet.dts_us))?;
        }

        if self.fragment_start_pts_us.is_none() {
            self.fragment_start_pts_us = Some(packet.dts_us);
        }
        self.total_video_frames += 1;
        self.pending_video.push(packet);
        Ok(())
    }

    pub fn write_audio(&mut self, packet: EncodedAudioPacket) -> Result<(), DomainError> {
        let idx = packet.track_index as usize;
        if idx >= self.config.audio_tracks.len() || packet.data.is_empty() {
            return Ok(());
        }

        if !self.init_written {
            let q = &mut self.preroll_audio[idx];
            if q.len() >= MAX_PREROLL_AUDIO_PER_TRACK {
                q.remove(0);
            }
            q.push(packet);
            return Ok(());
        }

        self.pending_audio[idx].push(packet);
        if self.pending_video.is_empty() && self.pending_audio[idx].len() >= 48 {
            self.flush_fragment(None)?;
        }
        Ok(())
    }

    pub fn finish(self) -> Result<u64, DomainError> {
        self.finish_with_end_pts(None)
    }

    pub fn finish_with_end_pts(mut self, end_pts_us: Option<u64>) -> Result<u64, DomainError> {
        let has_pending_audio = self.pending_audio.iter().any(|v| !v.is_empty());
        if self.init_written && (!self.pending_video.is_empty() || has_pending_audio) {
            let final_end = end_pts_us.and_then(|end| {
                self.pending_video
                    .last()
                    .filter(|last| end > last.dts_us)
                    .map(|_| end)
            });
            self.flush_fragment(final_end)?;
        }
        self.writer
            .flush()
            .map_err(|e| DomainError::Engine(e.to_string()))?;

        if let Some(mehd_off) = self.mehd_duration_offset
            && self.total_duration_us > 0
        {
            let file = self.writer.get_mut();
            file.seek(SeekFrom::Start(mehd_off))
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            file.write_all(&self.total_duration_us.to_be_bytes())
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            file.seek(SeekFrom::End(0))
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            file.flush()
                .map_err(|e| DomainError::Engine(e.to_string()))?;
        }
        Ok(self.bytes_written)
    }

    pub fn total_video_frames(&self) -> u64 {
        self.total_video_frames
    }

    fn promote_preroll_audio(&mut self, first_video_dts_us: u64) {
        let tolerance_us = 25_000_u64;
        for idx in 0..self.preroll_audio.len() {
            let drained = std::mem::take(&mut self.preroll_audio[idx]);
            for pkt in drained {
                if pkt.pts_us.saturating_add(tolerance_us) >= first_video_dts_us {
                    self.pending_audio[idx].push(pkt);
                }
            }
        }
    }

    fn write_init_segment(&mut self, codec_config: Option<&[u8]>) -> Result<(), DomainError> {
        let ftyp = Ftyp {
            major_brand: FourCC::new(b"isom"),
            minor_version: 512,
            compatible_brands: vec![
                FourCC::new(b"isom"),
                FourCC::new(b"iso5"),
                FourCC::new(b"iso6"),
                FourCC::new(b"mp41"),
                FourCC::new(b"mp42"),
            ],
        };

        let video_codec_entry = build_video_codec_entry(&self.config, codec_config);
        let mut tracks = vec![build_video_track(&self.config, video_codec_entry)];
        let mut trexes = vec![Trex {
            track_id: VIDEO_TRACK_ID,
            default_sample_description_index: 1,
            default_sample_duration: 1_000_000 / self.config.fps.max(1),
            default_sample_size: 0,
            default_sample_flags: DELTA_SAMPLE_FLAGS,
        }];

        for (idx, audio_cfg) in self.config.audio_tracks.iter().enumerate() {
            let track_id = AUDIO_TRACK_BASE_ID + idx as u32;
            tracks.push(build_audio_track(track_id, audio_cfg));
            trexes.push(Trex {
                track_id,
                default_sample_description_index: 1,
                default_sample_duration: 1024,
                default_sample_size: 0,
                default_sample_flags: KEYFRAME_SAMPLE_FLAGS,
            });
        }

        let moov = Moov {
            mvhd: Mvhd {
                creation_time: 0,
                modification_time: 0,
                timescale: VIDEO_TIMESCALE,
                duration: Some(0),
                rate: FixedPoint::from(1u16),
                volume: FixedPoint::from(1u8),
                matrix: Matrix::default(),
                next_track_id: AUDIO_TRACK_BASE_ID + self.config.audio_tracks.len() as u32,
            },
            mvex: Some(Mvex {
                mehd: Some(Mehd {
                    fragment_duration: 0,
                }),
                trex: trexes,
            }),
            trak: tracks,
            ..Default::default()
        };

        let mut buf = Vec::with_capacity(2048);
        ftyp.encode(&mut buf)
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        moov.encode(&mut buf)
            .map_err(|e| DomainError::Engine(e.to_string()))?;

        self.mehd_duration_offset = buf
            .windows(16)
            .position(|w| {
                &w[0..4] == b"mehd" && w[4] == 1 && w[5..8] == [0, 0, 0] && w[8..16] == [0; 8]
            })
            .map(|pos| (pos + 8) as u64);

        self.writer
            .write_all(&buf)
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        self.bytes_written += buf.len() as u64;
        Ok(())
    }

    fn flush_fragment(&mut self, next_video_dts_us: Option<u64>) -> Result<(), DomainError> {
        let mut trafs = Vec::with_capacity(1 + self.config.audio_tracks.len());
        self.payload_buf.clear();
        let mut track_payload_offsets = Vec::with_capacity(1 + self.config.audio_tracks.len());

        if !self.pending_video.is_empty() {
            let base_dts = self.pending_video[0].dts_us;
            let payload_offset = self.payload_buf.len();
            let count = self.pending_video.len();
            let default_dur = (1_000_000 / self.config.fps.max(1) as u64).max(1);
            let mut entries = Vec::with_capacity(count);
            let mut frag_end_dts = base_dts;

            for i in 0..count {
                let pkt = &self.pending_video[i];
                let dur_us = if i + 1 < count {
                    self.pending_video[i + 1]
                        .dts_us
                        .saturating_sub(pkt.dts_us)
                        .max(1)
                } else if let Some(next_dts) = next_video_dts_us {
                    next_dts.saturating_sub(pkt.dts_us).max(1)
                } else {
                    pkt.duration_us.max(default_dur)
                };
                let clamped_dur = dur_us.min(u32::MAX as u64) as u32;
                frag_end_dts = pkt.dts_us.saturating_add(clamped_dur as u64);
                let cts = pkt.pts_us as i64 - pkt.dts_us as i64;
                entries.push(TrunEntry {
                    duration: Some(clamped_dur),
                    size: Some(pkt.data.len() as u32),
                    flags: Some(if pkt.is_keyframe {
                        KEYFRAME_SAMPLE_FLAGS
                    } else {
                        DELTA_SAMPLE_FLAGS
                    }),
                    cts: if cts != 0 { Some(cts) } else { None },
                });
                self.payload_buf.extend_from_slice(&pkt.data);
            }
            self.pending_video.clear();
            self.total_duration_us = self.total_duration_us.max(frag_end_dts);

            trafs.push(Traf {
                tfhd: Tfhd {
                    track_id: VIDEO_TRACK_ID,
                    default_base_is_moof: true,
                    ..Default::default()
                },
                tfdt: Some(Tfdt {
                    base_media_decode_time: base_dts,
                }),
                trun: vec![Trun {
                    data_offset: Some(0),
                    samples: TrunSamples::Explicit(entries),
                }],
                ..Default::default()
            });
            track_payload_offsets.push(payload_offset);
        }

        let video_base_us = self.first_video_dts_us.unwrap_or(0);
        for idx in 0..self.config.audio_tracks.len() {
            if self.pending_audio[idx].is_empty() {
                continue;
            }
            let audio_cfg = &self.config.audio_tracks[idx];
            let sr = audio_cfg.sample_rate.max(8_000) as u64;
            let track_id = AUDIO_TRACK_BASE_ID + idx as u32;
            let base_tick = match self.next_audio_tick[idx] {
                Some(t) => t,
                None => {
                    let first_pts = self.pending_audio[idx][0].pts_us;
                    let rel_us = first_pts.saturating_sub(video_base_us);
                    (rel_us.saturating_mul(sr)) / 1_000_000
                }
            };
            let payload_offset = self.payload_buf.len();
            let mut entries = Vec::with_capacity(self.pending_audio[idx].len());
            let mut cur_tick = base_tick;

            for pkt in self.pending_audio[idx].drain(..) {
                let sample_ticks = if pkt.sample_frames > 0 {
                    pkt.sample_frames
                } else {
                    ((pkt.duration_us.saturating_mul(sr)) / 1_000_000).max(1) as u32
                };
                cur_tick = cur_tick.saturating_add(sample_ticks as u64);
                entries.push(TrunEntry {
                    duration: Some(sample_ticks),
                    size: Some(pkt.data.len() as u32),
                    flags: Some(KEYFRAME_SAMPLE_FLAGS),
                    cts: None,
                });
                self.payload_buf.extend_from_slice(&pkt.data);
            }
            self.next_audio_tick[idx] = Some(cur_tick);
            let audio_end_us = (cur_tick.saturating_mul(1_000_000)) / sr;
            self.total_duration_us = self.total_duration_us.max(audio_end_us);

            trafs.push(Traf {
                tfhd: Tfhd {
                    track_id,
                    default_base_is_moof: true,
                    ..Default::default()
                },
                tfdt: Some(Tfdt {
                    base_media_decode_time: base_tick,
                }),
                trun: vec![Trun {
                    data_offset: Some(0),
                    samples: TrunSamples::Explicit(entries),
                }],
                ..Default::default()
            });
            track_payload_offsets.push(payload_offset);
        }

        self.fragment_start_pts_us = None;
        if trafs.is_empty() {
            return Ok(());
        }

        let mut moof = Moof {
            mfhd: Mfhd {
                sequence_number: self.sequence_number,
            },
            traf: trafs,
        };

        self.moof_probe_buf.clear();
        moof.encode(&mut self.moof_probe_buf)
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        let moof_size = self.moof_probe_buf.len() as i32;

        for (traf, rel_off) in moof.traf.iter_mut().zip(track_payload_offsets.iter()) {
            if let Some(trun) = traf.trun.first_mut() {
                trun.data_offset = Some(moof_size + 8 + *rel_off as i32);
            }
        }

        self.moof_bytes_buf.clear();
        moof.encode(&mut self.moof_bytes_buf)
            .map_err(|e| DomainError::Engine(e.to_string()))?;

        let mdat_len = self.payload_buf.len();
        let mdat_box_size = u32::try_from(mdat_len.saturating_add(8)).map_err(|_| {
            DomainError::Engine("프래그먼트 크기가 4GB 제한을 초과했습니다".to_string())
        })?;
        let mut mdat_hdr = [0u8; 8];
        mdat_hdr[0..4].copy_from_slice(&mdat_box_size.to_be_bytes());
        mdat_hdr[4..8].copy_from_slice(b"mdat");

        self.writer
            .write_all(&self.moof_bytes_buf)
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        self.writer
            .write_all(&mdat_hdr)
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        self.writer
            .write_all(&self.payload_buf)
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        self.writer
            .flush()
            .map_err(|e| DomainError::Engine(e.to_string()))?;

        self.bytes_written += self.moof_bytes_buf.len() as u64 + 8 + mdat_len as u64;
        self.sequence_number = self.sequence_number.saturating_add(1);
        Ok(())
    }
}

pub fn write_packets_to_fmp4(
    path: &Path,
    config: MuxConfig,
    video_packets: &[EncodedVideoPacket],
    audio_packets: &[EncodedAudioPacket],
) -> Result<u64, DomainError> {
    let mut muxer = FragmentedMp4Muxer::create(path, config)?;
    let mut a_idx = 0usize;
    for vp in video_packets {
        while a_idx < audio_packets.len() && audio_packets[a_idx].pts_us <= vp.pts_us {
            muxer.write_audio(audio_packets[a_idx].clone())?;
            a_idx += 1;
        }
        muxer.write_video(vp.clone())?;
    }
    while a_idx < audio_packets.len() {
        muxer.write_audio(audio_packets[a_idx].clone())?;
        a_idx += 1;
    }
    muxer.finish()
}

pub fn probe_fmp4_duration_secs(path: &Path) -> Option<f64> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut timescale = VIDEO_TIMESCALE;
    let mut max_end_ticks: u64 = 0;

    while let Ok(header) = Header::read_from(&mut reader) {
        let body_len = header.size.map(|s| s as u64);
        match header.kind {
            Moov::KIND => {
                if let Ok(moov) = Moov::read_atom(&header, &mut reader) {
                    if let Some(trak) = moov.trak.first()
                        && trak.mdia.mdhd.timescale > 0
                    {
                        timescale = trak.mdia.mdhd.timescale;
                    }
                    if let Some(mehd_dur) = moov
                        .mvex
                        .as_ref()
                        .and_then(|m| m.mehd.as_ref())
                        .map(|m| m.fragment_duration)
                        && mehd_dur > 0
                        && moov.mvhd.timescale > 0
                    {
                        return Some(mehd_dur as f64 / moov.mvhd.timescale as f64);
                    }
                    if let Some(dur) = moov.mvhd.duration
                        && dur > 0
                        && moov.mvhd.timescale > 0
                    {
                        return Some(dur as f64 / moov.mvhd.timescale as f64);
                    }
                }
            }
            Moof::KIND => {
                if let Ok(moof) = Moof::read_atom(&header, &mut reader)
                    && let Some(traf) = moof
                        .traf
                        .iter()
                        .find(|t| t.tfhd.track_id == VIDEO_TRACK_ID)
                        .or_else(|| moof.traf.first())
                {
                    let base = traf
                        .tfdt
                        .as_ref()
                        .map(|d| d.base_media_decode_time)
                        .unwrap_or(0);
                    let mut frag_dur = 0u64;
                    let default_dur = traf.tfhd.default_sample_duration.unwrap_or(0) as u64;
                    for trun in &traf.trun {
                        for entry in trun.samples.iter() {
                            frag_dur += entry.duration.map(|d| d as u64).unwrap_or(default_dur);
                        }
                    }
                    max_end_ticks = max_end_ticks.max(base.saturating_add(frag_dur));
                }
            }
            _ => match body_len {
                Some(len) => {
                    if reader.seek(SeekFrom::Current(len as i64)).is_err() {
                        break;
                    }
                }
                None => break,
            },
        }
    }

    if max_end_ticks > 0 {
        Some(max_end_ticks as f64 / timescale.max(1) as f64)
    } else {
        None
    }
}

pub fn trim_fmp4_lossless(
    input_path: &Path,
    output_path: &Path,
    start_secs: f64,
    end_secs: f64,
) -> Result<u64, DomainError> {
    if end_secs <= start_secs || start_secs < 0.0 {
        return Err(DomainError::Engine(
            "자르기 구간이 올바르지 않습니다".to_string(),
        ));
    }

    let in_file = File::open(input_path).map_err(|e| DomainError::Engine(e.to_string()))?;
    let mut reader = BufReader::new(in_file);

    let mut ftyp_box: Option<Ftyp> = None;
    let mut moov_box: Option<Moov> = None;
    let mut fragments: Vec<(Moof, Vec<u8>)> = Vec::new();
    let mut track_timescales: HashMap<u32, u32> = HashMap::new();

    while let Ok(header) = Header::read_from(&mut reader) {
        match header.kind {
            Ftyp::KIND => {
                ftyp_box = Some(
                    Ftyp::read_atom(&header, &mut reader)
                        .map_err(|e| DomainError::Engine(e.to_string()))?,
                );
            }
            Moov::KIND => {
                let moov = Moov::read_atom(&header, &mut reader)
                    .map_err(|e| DomainError::Engine(e.to_string()))?;
                for trak in &moov.trak {
                    if trak.mdia.mdhd.timescale > 0 {
                        track_timescales.insert(trak.tkhd.track_id, trak.mdia.mdhd.timescale);
                    }
                }
                moov_box = Some(moov);
            }
            Moof::KIND => {
                let moof = Moof::read_atom(&header, &mut reader)
                    .map_err(|e| DomainError::Engine(e.to_string()))?;
                let next_header = Header::read_from(&mut reader)
                    .map_err(|e| DomainError::Engine(e.to_string()))?;
                if next_header.kind != Mdat::KIND {
                    return Err(DomainError::Engine(
                        "fMP4 프래그먼트 구조가 손상되었습니다".to_string(),
                    ));
                }
                let size = next_header.size.unwrap_or(0);
                let mut mdat_payload = vec![0u8; size];
                reader
                    .read_exact(&mut mdat_payload)
                    .map_err(|e| DomainError::Engine(e.to_string()))?;
                fragments.push((moof, mdat_payload));
            }
            _ => {
                if let Some(len) = header.size {
                    reader
                        .seek(SeekFrom::Current(len as i64))
                        .map_err(|e| DomainError::Engine(e.to_string()))?;
                } else {
                    break;
                }
            }
        }
    }

    let ftyp = ftyp_box.ok_or_else(|| DomainError::Engine("ftyp 박스가 없습니다".to_string()))?;
    let mut moov =
        moov_box.ok_or_else(|| DomainError::Engine("moov 박스가 없습니다".to_string()))?;

    let video_timescale = *track_timescales
        .get(&VIDEO_TRACK_ID)
        .unwrap_or(&VIDEO_TIMESCALE);
    let movie_timescale = moov.mvhd.timescale.max(1);

    let selected: Vec<(Moof, Vec<u8>)> = fragments
        .into_iter()
        .filter(|(moof, _)| {
            let Some(ref_traf) = moof
                .traf
                .iter()
                .find(|t| t.tfhd.track_id == VIDEO_TRACK_ID)
                .or_else(|| moof.traf.first())
            else {
                return false;
            };
            let ts = *track_timescales
                .get(&ref_traf.tfhd.track_id)
                .unwrap_or(&video_timescale) as f64;
            let base = ref_traf
                .tfdt
                .as_ref()
                .map(|d| d.base_media_decode_time)
                .unwrap_or(0);
            let secs = base as f64 / ts.max(1.0);
            secs >= start_secs && secs < end_secs
        })
        .collect();

    if selected.is_empty() {
        return Err(DomainError::Engine(
            "선택한 시간 범위에 포함되는 키프레임 구간이 없습니다".to_string(),
        ));
    }

    let base_video_offset = selected
        .iter()
        .find_map(|(moof, _)| {
            moof.traf
                .iter()
                .find(|t| t.tfhd.track_id == VIDEO_TRACK_ID)
                .and_then(|t| t.tfdt.as_ref())
                .map(|d| d.base_media_decode_time)
        })
        .unwrap_or(0);

    let mut base_offsets: HashMap<u32, u64> = HashMap::new();
    base_offsets.insert(VIDEO_TRACK_ID, base_video_offset);
    for (moof, _) in &selected {
        for traf in &moof.traf {
            if let Some(tfdt) = &traf.tfdt {
                base_offsets
                    .entry(traf.tfhd.track_id)
                    .or_insert(tfdt.base_media_decode_time);
            }
        }
    }

    let trimmed_total_movie_ticks: u64 = selected
        .iter()
        .flat_map(|(moof, _)| moof.traf.iter())
        .map(|traf| {
            let tid = traf.tfhd.track_id;
            let ts = *track_timescales.get(&tid).unwrap_or(&video_timescale) as u128;
            let base_off = *base_offsets.get(&tid).unwrap_or(&0);
            let base = traf
                .tfdt
                .as_ref()
                .map(|d| d.base_media_decode_time)
                .unwrap_or(0)
                .saturating_sub(base_off);
            let default_dur = traf.tfhd.default_sample_duration.unwrap_or(0) as u64;
            let frag_dur: u64 = traf
                .trun
                .iter()
                .flat_map(|tr| tr.samples.iter())
                .map(|e| e.duration.map(|d| d as u64).unwrap_or(default_dur))
                .sum();
            let end_track_ticks = base.saturating_add(frag_dur) as u128;
            ((end_track_ticks * movie_timescale as u128) / ts.max(1)) as u64
        })
        .max()
        .unwrap_or(0);

    if let Some(mvex) = &mut moov.mvex {
        mvex.mehd = Some(Mehd {
            fragment_duration: trimmed_total_movie_ticks,
        });
    }

    let out_file = File::create(output_path).map_err(|e| DomainError::Engine(e.to_string()))?;
    let mut writer = BufWriter::new(out_file);
    let mut written = 0u64;

    let mut init_buf = Vec::new();
    ftyp.encode(&mut init_buf)
        .map_err(|e| DomainError::Engine(e.to_string()))?;
    moov.encode(&mut init_buf)
        .map_err(|e| DomainError::Engine(e.to_string()))?;
    writer
        .write_all(&init_buf)
        .map_err(|e| DomainError::Engine(e.to_string()))?;
    written += init_buf.len() as u64;

    for (idx, (mut moof, payload)) in selected.into_iter().enumerate() {
        moof.mfhd.sequence_number = (idx + 1) as u32;
        for traf in &mut moof.traf {
            if let Some(tfdt) = &mut traf.tfdt {
                let off = *base_offsets.get(&traf.tfhd.track_id).unwrap_or(&0);
                tfdt.base_media_decode_time = tfdt.base_media_decode_time.saturating_sub(off);
            }
        }
        let mut moof_buf = Vec::new();
        moof.encode(&mut moof_buf)
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        writer
            .write_all(&moof_buf)
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        let mdat = Mdat { data: payload };
        mdat.write_to(&mut writer)
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        written += moof_buf.len() as u64 + 8 + mdat.data.len() as u64;
    }

    writer
        .flush()
        .map_err(|e| DomainError::Engine(e.to_string()))?;
    Ok(written)
}

pub fn save_bgra_png(path: &Path, width: u32, height: u32, bgra: &[u8]) -> Result<(), DomainError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or(DomainError::InvalidResolution(width, height))?;
    if bgra.len() < expected {
        return Err(DomainError::Engine(
            "스크린샷 픽셀 버퍼 크기가 해상도와 일치하지 않습니다".to_string(),
        ));
    }
    let mut rgba = bgra[..expected].to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(width, height, rgba)
        .ok_or_else(|| DomainError::Engine("PNG 이미지 버퍼 생성에 실패했습니다".to_string()))?;
    img.save(path)
        .map_err(|e| DomainError::Engine(e.to_string()))?;
    Ok(())
}

fn build_video_codec_entry(config: &MuxConfig, codec_config: Option<&[u8]>) -> Codec {
    let visual = Visual {
        data_reference_index: 1,
        width: config.width.min(u16::MAX as u32) as u16,
        height: config.height.min(u16::MAX as u32) as u16,
        horizresolution: FixedPoint::from(72u16),
        vertresolution: FixedPoint::from(72u16),
        frame_count: 1,
        compressor: "SmoothCap".into(),
        depth: 24,
    };

    let bt709_colr = vec![Colr::Nclx {
        colour_primaries: 1,
        transfer_characteristics: 1,
        matrix_coefficients: 1,
        full_range_flag: false,
    }];
    let square_pasp = Some(Pasp {
        h_spacing: 1,
        v_spacing: 1,
    });

    match config.video_codec {
        VideoCodec::Av1 => {
            let av1c = codec_config
                .and_then(decode_box_or_body::<Av1c>)
                .unwrap_or_else(|| Av1c {
                    seq_profile: 0,
                    seq_level_idx_0: 13,
                    seq_tier_0: false,
                    high_bitdepth: false,
                    twelve_bit: false,
                    monochrome: false,
                    chroma_subsampling_x: true,
                    chroma_subsampling_y: true,
                    chroma_sample_position: 0,
                    initial_presentation_delay: None,
                    config_obus: codec_config.map(|b| b.to_vec()).unwrap_or_default(),
                });
            Codec::Av01(Av01 {
                visual,
                av1c,
                colr: bt709_colr,
                pasp: square_pasp,
                ..Default::default()
            })
        }
        VideoCodec::Hevc | VideoCodec::ProRes => {
            let hvcc = codec_config
                .and_then(decode_box_or_body::<Hvcc>)
                .unwrap_or_else(|| Hvcc {
                    configuration_version: 1,
                    general_profile_idc: 1,
                    general_level_idc: 153,
                    chroma_format_idc: 1,
                    length_size_minus_one: 3,
                    ..Default::default()
                });
            Codec::Hvc1(Hvc1 {
                visual,
                hvcc,
                colr: bt709_colr,
                pasp: square_pasp,
                ..Default::default()
            })
        }
        VideoCodec::H264 => {
            let avcc = codec_config
                .and_then(decode_box_or_body::<Avcc>)
                .unwrap_or_else(|| Avcc {
                    configuration_version: 1,
                    avc_profile_indication: 100,
                    profile_compatibility: 0,
                    avc_level_indication: 51,
                    length_size: 4,
                    sequence_parameter_sets: Vec::new(),
                    picture_parameter_sets: Vec::new(),
                    ext: None,
                });
            Codec::Avc1(Avc1 {
                visual,
                avcc,
                colr: bt709_colr,
                pasp: square_pasp,
                ..Default::default()
            })
        }
    }
}

fn self_contained_dinf() -> Dinf {
    Dinf {
        dref: Dref {
            entries: vec![DrefEntry::Url(Url {
                location: String::new(),
            })],
        },
    }
}

fn decode_box_or_body<T: Atom>(raw: &[u8]) -> Option<T> {
    let mut slice = raw;
    if let Ok(atom) = T::decode(&mut slice) {
        return Some(atom);
    }
    let mut body = raw;
    if let Ok(atom) = T::decode_body(&mut body) {
        return Some(atom);
    }
    let mut any_slice = raw;
    if let Ok(Any::Hvcc(_)) | Ok(Any::Avcc(_)) | Ok(Any::Av1c(_)) = Any::decode(&mut any_slice) {
        let mut retry = raw;
        return T::decode(&mut retry).ok();
    }
    None
}

fn build_video_track(config: &MuxConfig, codec: Codec) -> Trak {
    Trak {
        tkhd: Tkhd {
            creation_time: 0,
            modification_time: 0,
            track_id: VIDEO_TRACK_ID,
            duration: Some(0),
            layer: 0,
            alternate_group: 0,
            enabled: true,
            in_movie: true,
            size_is_aspect_ratio: false,
            volume: FixedPoint::from(0u8),
            matrix: Matrix::default(),
            width: FixedPoint::from(config.width.min(u16::MAX as u32) as u16),
            height: FixedPoint::from(config.height.min(u16::MAX as u32) as u16),
        },
        mdia: Mdia {
            mdhd: Mdhd {
                creation_time: 0,
                modification_time: 0,
                timescale: VIDEO_TIMESCALE,
                duration: Some(0),
                language: "und".to_string(),
            },
            hdlr: Hdlr {
                handler: FourCC::new(b"vide"),
                name: "SmoothCap Video".to_string(),
            },
            minf: Minf {
                vmhd: Some(Vmhd::default()),
                smhd: None,
                nmhd: None,
                sthd: None,
                hmhd: None,
                dinf: self_contained_dinf(),
                stbl: Stbl {
                    stsd: Stsd {
                        codecs: vec![codec],
                    },
                    stts: Stts::default(),
                    ctts: None,
                    stss: None,
                    stsc: Stsc::default(),
                    stsz: Stsz::default(),
                    stco: Some(Stco::default()),
                    co64: None,
                    sbgp: Vec::new(),
                    sgpd: Vec::new(),
                    subs: Vec::new(),
                    saiz: Vec::new(),
                    saio: Vec::new(),
                    cslg: None,
                },
            },
            elng: None,
        },
        ..Default::default()
    }
}

fn build_audio_track(track_id: u32, cfg: &AudioTrackConfig) -> Trak {
    let sr = cfg.sample_rate.max(8_000);
    let freq_index = match sr {
        96_000 => 0,
        88_200 => 1,
        64_000 => 2,
        48_000 => 3,
        44_100 => 4,
        32_000 => 5,
        24_000 => 6,
        22_050 => 7,
        16_000 => 8,
        _ => 3,
    };
    let channels = cfg.channels.clamp(1, 2);
    let audio = Audio {
        data_reference_index: 1,
        channel_count: channels,
        sample_size: 16,
        sample_rate: FixedPoint::from(sr.min(u16::MAX as u32) as u16),
    };

    let codec = match cfg.codec {
        AudioCodec::Aac => {
            let asc = cfg.audio_specific_config.clone().unwrap_or_default();
            let bitrate = cfg.bitrate_bps.clamp(64_000, 512_000);
            Codec::Mp4a(Mp4a {
                audio,
                esds: Esds {
                    es_desc: esds::EsDescriptor {
                        es_id: track_id as u16,
                        depends_on_es_id: None,
                        url: None,
                        ocr_es_id: None,
                        stream_priority: 0,
                        dec_config: esds::DecoderConfig {
                            object_type_indication: 0x40,
                            stream_type: 5,
                            up_stream: 0,
                            buffer_size_db: Default::default(),
                            max_bitrate: bitrate,
                            avg_bitrate: bitrate,
                            dec_specific: Some(esds::DecoderSpecific {
                                profile: 2,
                                freq_index,
                                chan_conf: channels as u8,
                                raw: asc,
                            }),
                        },
                        sl_config: esds::SLConfig {},
                    },
                },
                btrt: None,
                taic: None,
            })
        }
        AudioCodec::Pcm16Le => Codec::Ipcm(Ipcm {
            audio,
            pcmc: Some(PcmC {
                big_endian: false,
                sample_size: 16,
            }),
            chnl: None,
            btrt: None,
        }),
    };

    Trak {
        tkhd: Tkhd {
            creation_time: 0,
            modification_time: 0,
            track_id,
            duration: Some(0),
            layer: 0,
            alternate_group: cfg.alternate_group,
            enabled: cfg.enabled,
            in_movie: true,
            size_is_aspect_ratio: false,
            volume: FixedPoint::from(1u8),
            matrix: Matrix::default(),
            width: FixedPoint::from(0u16),
            height: FixedPoint::from(0u16),
        },
        mdia: Mdia {
            mdhd: Mdhd {
                creation_time: 0,
                modification_time: 0,
                timescale: sr,
                duration: Some(0),
                language: "und".to_string(),
            },
            hdlr: Hdlr {
                handler: FourCC::new(b"soun"),
                name: cfg.name.clone(),
            },
            minf: Minf {
                vmhd: None,
                smhd: Some(Smhd::default()),
                nmhd: None,
                sthd: None,
                hmhd: None,
                dinf: self_contained_dinf(),
                stbl: Stbl {
                    stsd: Stsd {
                        codecs: vec![codec],
                    },
                    stts: Stts::default(),
                    ctts: None,
                    stss: None,
                    stsc: Stsc::default(),
                    stsz: Stsz::default(),
                    stco: Some(Stco::default()),
                    co64: None,
                    sbgp: Vec::new(),
                    sgpd: Vec::new(),
                    subs: Vec::new(),
                    saiz: Vec::new(),
                    saio: Vec::new(),
                    cslg: None,
                },
            },
            elng: None,
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn writes_probes_and_losslessly_trims_fmp4() {
        let dir = std::env::temp_dir().join("smoothcap_mux_test");
        let _ = std::fs::create_dir_all(&dir);
        let full_path = dir.join("sample_240fps.mp4");
        let trim_path = dir.join("sample_trimmed.mp4");

        let cfg = MuxConfig {
            width: 2560,
            height: 1440,
            fps: 240,
            video_codec: VideoCodec::Hevc,
            audio_tracks: Vec::new(),
        };

        let mut packets = Vec::new();
        for sec in 0..4_u64 {
            for f in 0..4_u64 {
                let pts_us = sec * 1_000_000 + f * 250_000;
                packets.push(EncodedVideoPacket {
                    codec: VideoCodec::Hevc,
                    pts_us,
                    dts_us: pts_us,
                    duration_us: 250_000,
                    is_keyframe: f == 0,
                    codec_config: None,
                    data: Arc::from(vec![0x00, 0x00, 0x00, 0x04, 0x26, 0x01, 0xAF, 0x00]),
                });
            }
        }

        let written = write_packets_to_fmp4(&full_path, cfg, &packets, &[]).unwrap();
        assert!(written > 200);

        let dur = probe_fmp4_duration_secs(&full_path).unwrap();
        assert!((dur - 4.0).abs() < 0.05, "unexpected duration: {dur}");

        let trimmed_bytes = trim_fmp4_lossless(&full_path, &trim_path, 1.0, 3.0).unwrap();
        assert!(trimmed_bytes > 100);
        let trimmed_dur = probe_fmp4_duration_secs(&trim_path).unwrap();
        assert!(
            (trimmed_dur - 2.0).abs() < 0.05,
            "unexpected trim duration: {trimmed_dur}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_self_contained_dref_mehd_and_contiguous_vfr_fragments() {
        let dir = std::env::temp_dir().join("smoothcap_mux_vfr_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("rebased_vfr.mp4");

        let cfg = MuxConfig {
            width: 3840,
            height: 2160,
            fps: 120,
            video_codec: VideoCodec::Hevc,
            audio_tracks: Vec::new(),
        };

        let mut muxer = FragmentedMp4Muxer::create(&path, cfg).unwrap();
        let base_offset = 45_000_000_u64;
        let pts_list = [0_u64, 500_000, 1_200_000, 2_100_000];
        for (idx, rel_pts) in pts_list.iter().enumerate() {
            muxer
                .write_video(EncodedVideoPacket {
                    codec: VideoCodec::Hevc,
                    pts_us: base_offset + rel_pts,
                    dts_us: base_offset + rel_pts,
                    duration_us: 8_333,
                    is_keyframe: idx == 0 || idx == 2,
                    codec_config: None,
                    data: Arc::from(vec![0x00, 0x00, 0x00, 0x04, 0x26, 0x01, 0xAF, 0x00]),
                })
                .unwrap();
        }
        muxer.finish_with_end_pts(Some(3_000_000)).unwrap();

        let file = File::open(&path).unwrap();
        let mut reader = BufReader::new(file);
        let mut saw_dref_url = false;
        let mut mehd_duration = None;
        let mut fragment_spans = Vec::new();

        while let Ok(header) = Header::read_from(&mut reader) {
            match header.kind {
                Moov::KIND => {
                    let moov = Moov::read_atom(&header, &mut reader).unwrap();
                    mehd_duration = moov
                        .mvex
                        .as_ref()
                        .and_then(|m| m.mehd.as_ref())
                        .map(|m| m.fragment_duration);
                    let dref = &moov.trak[0].mdia.minf.dinf.dref;
                    saw_dref_url = dref.entries.len() == 1
                        && matches!(&dref.entries[0], DrefEntry::Url(u) if u.location.is_empty());
                }
                Moof::KIND => {
                    let moof = Moof::read_atom(&header, &mut reader).unwrap();
                    let traf = &moof.traf[0];
                    let base = traf.tfdt.as_ref().unwrap().base_media_decode_time;
                    let total_dur: u64 = traf.trun[0]
                        .samples
                        .iter()
                        .map(|s| s.duration.unwrap() as u64)
                        .sum();
                    fragment_spans.push((base, base + total_dur));
                }
                _ => {
                    if let Some(len) = header.size {
                        reader.seek(SeekFrom::Current(len as i64)).unwrap();
                    } else {
                        break;
                    }
                }
            }
        }

        assert!(saw_dref_url, "dref must contain self-contained url entry");
        assert_eq!(mehd_duration, Some(3_000_000));
        assert_eq!(fragment_spans.len(), 2);
        assert_eq!(fragment_spans[0], (0, 1_200_000));
        assert_eq!(fragment_spans[1], (1_200_000, 3_000_000));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn muxes_and_trims_synchronized_multi_track_audio_and_video() {
        let dir = std::env::temp_dir().join("smoothcap_mux_av_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("av_multi.mp4");
        let trim_path = dir.join("av_trimmed.mp4");

        let cfg = MuxConfig {
            width: 1920,
            height: 1080,
            fps: 60,
            video_codec: VideoCodec::H264,
            audio_tracks: vec![
                AudioTrackConfig {
                    name: "SmoothCap Mix".to_string(),
                    codec: AudioCodec::Aac,
                    sample_rate: 48_000,
                    channels: 2,
                    bitrate_bps: 320_000,
                    audio_specific_config: Some(vec![0x11, 0x90]),
                    enabled: true,
                    alternate_group: 1,
                },
                AudioTrackConfig {
                    name: "SmoothCap System".to_string(),
                    codec: AudioCodec::Aac,
                    sample_rate: 48_000,
                    channels: 2,
                    bitrate_bps: 320_000,
                    audio_specific_config: Some(vec![0x11, 0x90]),
                    enabled: false,
                    alternate_group: 1,
                },
                AudioTrackConfig {
                    name: "SmoothCap Mic".to_string(),
                    codec: AudioCodec::Aac,
                    sample_rate: 48_000,
                    channels: 2,
                    bitrate_bps: 320_000,
                    audio_specific_config: Some(vec![0x11, 0x90]),
                    enabled: false,
                    alternate_group: 1,
                },
            ],
        };

        let mut video_packets = Vec::new();
        for sec in 0..3_u64 {
            for f in 0..2_u64 {
                let pts = sec * 1_000_000 + f * 500_000;
                video_packets.push(EncodedVideoPacket {
                    codec: VideoCodec::H264,
                    pts_us: pts,
                    dts_us: pts,
                    duration_us: 500_000,
                    is_keyframe: f == 0,
                    codec_config: None,
                    data: Arc::from(vec![0x00, 0x00, 0x00, 0x04, 0x65, 0x88, 0x84, 0x21]),
                });
            }
        }

        let mut audio_packets = Vec::new();
        for pkt_idx in 0..140_u64 {
            let pts_us = (pkt_idx * 1024 * 1_000_000) / 48_000;
            for track_index in 0..3_u8 {
                audio_packets.push(EncodedAudioPacket {
                    codec: AudioCodec::Aac,
                    pts_us,
                    duration_us: 21_333,
                    sample_frames: 1024,
                    track_index,
                    sample_rate: 48_000,
                    channels: 2,
                    data: Arc::from(vec![0x21, 0x10, 0x04, 0x60, 0x8C, 0x1C]),
                });
            }
        }

        let bytes = write_packets_to_fmp4(&path, cfg, &video_packets, &audio_packets).unwrap();
        assert!(bytes > 500);

        let file = File::open(&path).unwrap();
        let mut reader = BufReader::new(file);
        let mut track_count = 0usize;
        let mut audio_tick_totals: HashMap<u32, u64> = HashMap::new();
        while let Ok(header) = Header::read_from(&mut reader) {
            match header.kind {
                Moov::KIND => {
                    let moov = Moov::read_atom(&header, &mut reader).unwrap();
                    track_count = moov.trak.len();
                    assert!(moov.trak[1].tkhd.enabled);
                    assert!(!moov.trak[2].tkhd.enabled);
                    assert_eq!(moov.trak[1].tkhd.alternate_group, 1);
                    assert_eq!(moov.trak[2].tkhd.alternate_group, 1);
                }
                Moof::KIND => {
                    let moof = Moof::read_atom(&header, &mut reader).unwrap();
                    for traf in &moof.traf {
                        if traf.tfhd.track_id >= AUDIO_TRACK_BASE_ID {
                            let ticks: u64 = traf.trun[0]
                                .samples
                                .iter()
                                .map(|s| s.duration.unwrap() as u64)
                                .sum();
                            *audio_tick_totals.entry(traf.tfhd.track_id).or_default() += ticks;
                        }
                    }
                }
                _ => {
                    if let Some(len) = header.size {
                        reader.seek(SeekFrom::Current(len as i64)).unwrap();
                    } else {
                        break;
                    }
                }
            }
        }
        assert_eq!(track_count, 4);
        assert_eq!(audio_tick_totals.get(&2), Some(&(140 * 1024)));
        assert_eq!(audio_tick_totals.get(&3), Some(&(140 * 1024)));
        assert_eq!(audio_tick_totals.get(&4), Some(&(140 * 1024)));

        trim_fmp4_lossless(&path, &trim_path, 1.0, 2.5).unwrap();
        let trimmed_dur = probe_fmp4_duration_secs(&trim_path).unwrap();
        assert!(
            (1.0..=2.1).contains(&trimmed_dur),
            "unexpected trimmed av dur: {trimmed_dur}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_valid_png_from_bgra() {
        let path = std::env::temp_dir().join("smoothcap_test_shot.png");
        let bgra = vec![0xFFu8; 4 * 4 * 4];
        save_bgra_png(&path, 4, 4, &bgra).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert!(meta.len() > 20);
        let _ = std::fs::remove_file(&path);
    }
}
