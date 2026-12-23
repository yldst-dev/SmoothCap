use smoothcap_domain::VideoCodec;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct ConvertedVideoUnit {
    pub data: Arc<[u8]>,
    pub is_keyframe: bool,
    pub codec_config: Option<Arc<[u8]>>,
}

/// Stateful bitstream normalizer for Media Foundation (and other Annex-B / OBU) video encoders.
///
/// - For H.264 (`avc1`): parses Annex-B NALUs, caches SPS/PPS, builds ISO/IEC 14496-15 `avcC`
///   decoder configuration record bytes, and emits 4-byte length-prefixed access units.
/// - For HEVC (`hvc1`): parses Annex-B NALUs, caches VPS/SPS/PPS, builds ISO/IEC 14496-15 `hvcC`
///   decoder configuration record bytes (including `profile_tier_level` from SPS RBSP), and emits
///   4-byte length-prefixed access units.
/// - For AV1 (`av01`): scans OBUs for `OBU_SEQUENCE_HEADER`, builds `av1C` configuration bytes,
///   strips temporal delimiter OBUs (`obu_type == 2`), and emits ISO-BMFF OBU samples.
pub struct BitstreamNormalizer {
    codec: VideoCodec,
    h264_sps: Option<Vec<u8>>,
    h264_pps: Option<Vec<u8>>,
    hevc_vps: Option<Vec<u8>>,
    hevc_sps: Option<Vec<u8>>,
    hevc_pps: Option<Vec<u8>>,
    cached_config: Option<Arc<[u8]>>,
}

impl BitstreamNormalizer {
    pub fn new(codec: VideoCodec) -> Self {
        Self {
            codec,
            h264_sps: None,
            h264_pps: None,
            hevc_vps: None,
            hevc_sps: None,
            hevc_pps: None,
            cached_config: None,
        }
    }

    pub fn process_sample(
        &mut self,
        raw: &[u8],
        hint_keyframe: bool,
    ) -> Option<ConvertedVideoUnit> {
        if raw.is_empty() {
            return None;
        }
        match self.codec {
            VideoCodec::H264 => self.process_h264(raw, hint_keyframe),
            VideoCodec::Hevc | VideoCodec::ProRes => self.process_hevc(raw, hint_keyframe),
            VideoCodec::Av1 => self.process_av1(raw, hint_keyframe),
        }
    }

    pub fn cached_config(&self) -> Option<Arc<[u8]>> {
        self.cached_config.clone()
    }

    fn process_h264(&mut self, raw: &[u8], hint_keyframe: bool) -> Option<ConvertedVideoUnit> {
        let nalus = split_annex_b_nalus(raw);
        if nalus.is_empty() {
            return None;
        }

        let mut payload = Vec::with_capacity(raw.len() + 16);
        let mut is_idr = hint_keyframe;
        let mut config_updated = false;

        for nal in nalus {
            if nal.is_empty() {
                continue;
            }
            let nal_type = nal[0] & 0x1F;
            match nal_type {
                7 => {
                    self.h264_sps = Some(nal.to_vec());
                    config_updated = true;
                }
                8 => {
                    self.h264_pps = Some(nal.to_vec());
                    config_updated = true;
                }
                9 => {
                    // Access Unit Delimiter is not required in avc1 sample payloads.
                }
                _ => {
                    if nal_type == 5 {
                        is_idr = true;
                    }
                    append_length_prefixed_nal(&mut payload, nal);
                }
            }
        }

        if config_updated
            && let (Some(sps), Some(pps)) = (&self.h264_sps, &self.h264_pps)
            && let Some(avcc) = build_avcc_record(sps, pps)
        {
            self.cached_config = Some(Arc::from(avcc));
        }

        if payload.is_empty() {
            return None;
        }

        let codec_config = if is_idr {
            self.cached_config.clone()
        } else {
            None
        };

        Some(ConvertedVideoUnit {
            data: Arc::from(payload),
            is_keyframe: is_idr,
            codec_config,
        })
    }

    fn process_hevc(&mut self, raw: &[u8], hint_keyframe: bool) -> Option<ConvertedVideoUnit> {
        let nalus = split_annex_b_nalus(raw);
        if nalus.is_empty() {
            return None;
        }

        let mut payload = Vec::with_capacity(raw.len() + 16);
        let mut is_irap = hint_keyframe;
        let mut config_updated = false;

        for nal in nalus {
            if nal.len() < 2 {
                continue;
            }
            let nal_type = (nal[0] >> 1) & 0x3F;
            match nal_type {
                32 => {
                    self.hevc_vps = Some(nal.to_vec());
                    config_updated = true;
                }
                33 => {
                    self.hevc_sps = Some(nal.to_vec());
                    config_updated = true;
                }
                34 => {
                    self.hevc_pps = Some(nal.to_vec());
                    config_updated = true;
                }
                35 => {
                    // Access Unit Delimiter is omitted in hvc1 sample payloads.
                }
                _ => {
                    if (16..=21).contains(&nal_type) {
                        is_irap = true;
                    }
                    append_length_prefixed_nal(&mut payload, nal);
                }
            }
        }

        if config_updated && let (Some(sps), Some(pps)) = (&self.hevc_sps, &self.hevc_pps) {
            let hvcc = build_hvcc_record(self.hevc_vps.as_deref(), sps, pps);
            self.cached_config = Some(Arc::from(hvcc));
        }

        if payload.is_empty() {
            return None;
        }

        let codec_config = if is_irap {
            self.cached_config.clone()
        } else {
            None
        };

        Some(ConvertedVideoUnit {
            data: Arc::from(payload),
            is_keyframe: is_irap,
            codec_config,
        })
    }

    fn process_av1(&mut self, raw: &[u8], hint_keyframe: bool) -> Option<ConvertedVideoUnit> {
        let mut out = Vec::with_capacity(raw.len());
        let mut is_keyframe = hint_keyframe;
        let mut pos = 0usize;

        while pos < raw.len() {
            let header = raw[pos];
            let obu_type = (header >> 3) & 0x0F;
            let has_extension = (header & 0x04) != 0;
            let has_size = (header & 0x02) != 0;

            let mut cursor = pos + 1;
            if has_extension {
                if cursor >= raw.len() {
                    break;
                }
                cursor += 1;
            }

            let obu_end = if has_size {
                let (payload_size, leb_bytes) = decode_leb128(&raw[cursor..])?;
                cursor += leb_bytes;
                let end = cursor.checked_add(payload_size)?;
                if end > raw.len() {
                    break;
                }
                end
            } else {
                raw.len()
            };

            let obu_slice = &raw[pos..obu_end];
            if obu_type == 1 {
                // OBU_SEQUENCE_HEADER
                let payload = &raw[cursor..obu_end];
                if let Some(av1c) = build_av1c_record(obu_slice, payload) {
                    self.cached_config = Some(Arc::from(av1c));
                }
                is_keyframe = true;
            }
            if obu_type != 2 {
                // Strip OBU_TEMPORAL_DELIMITER per AV1-ISOBMFF.
                out.extend_from_slice(obu_slice);
            }
            pos = obu_end;
        }

        if out.is_empty() {
            out.extend_from_slice(raw);
        }

        let codec_config = if is_keyframe {
            self.cached_config.clone()
        } else {
            None
        };

        Some(ConvertedVideoUnit {
            data: Arc::from(out),
            is_keyframe,
            codec_config,
        })
    }
}

/// Splits an Annex-B byte stream (`00 00 01` or `00 00 00 01` start codes) into raw NAL units.
pub fn split_annex_b_nalus(data: &[u8]) -> Vec<&[u8]> {
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i + 2 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                starts.push((i, i + 3));
                i += 3;
                continue;
            }
            if i + 3 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, i + 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }

    if starts.is_empty() {
        return Vec::new();
    }

    let mut nalus = Vec::with_capacity(starts.len());
    for idx in 0..starts.len() {
        let (_, payload_start) = starts[idx];
        let payload_end = if idx + 1 < starts.len() {
            starts[idx + 1].0
        } else {
            data.len()
        };
        let mut end = payload_end;
        while end > payload_start && data[end - 1] == 0 {
            end -= 1;
        }
        if end > payload_start {
            nalus.push(&data[payload_start..end]);
        }
    }
    nalus
}

fn append_length_prefixed_nal(dst: &mut Vec<u8>, nal: &[u8]) {
    let Ok(len) = u32::try_from(nal.len()) else {
        return;
    };
    dst.extend_from_slice(&len.to_be_bytes());
    dst.extend_from_slice(nal);
}

/// Builds an ISO/IEC 14496-15 `AVCDecoderConfigurationRecord` (`avcC` box body).
pub fn build_avcc_record(sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    if sps.len() < 4 || pps.is_empty() {
        return None;
    }
    let sps_len = u16::try_from(sps.len()).ok()?;
    let pps_len = u16::try_from(pps.len()).ok()?;

    let mut out = Vec::with_capacity(11 + sps.len() + pps.len());
    out.push(1); // configurationVersion
    out.push(sps[1]); // AVCProfileIndication
    out.push(sps[2]); // profile_compatibility
    out.push(sps[3]); // AVCLevelIndication
    out.push(0xFF); // 6 reserved '1' bits + lengthSizeMinusOne (3 => 4 bytes)
    out.push(0xE1); // 3 reserved '1' bits + numOfSequenceParameterSets (1)
    out.extend_from_slice(&sps_len.to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1); // numOfPictureParameterSets (1)
    out.extend_from_slice(&pps_len.to_be_bytes());
    out.extend_from_slice(pps);
    Some(out)
}

/// Builds an ISO/IEC 14496-15 `HEVCDecoderConfigurationRecord` (`hvcC` box body).
pub fn build_hvcc_record(vps: Option<&[u8]>, sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut profile_byte = 1u8; // Main profile, tier 0, space 0
    let mut compat_flags = [0x60u8, 0, 0, 0];
    let mut constraint_flags = [0u8; 6];
    let mut level_idc = 153u8; // Level 5.1 fallback
    let mut num_temporal_layers = 1u8;
    let mut temporal_id_nested = true;

    if sps.len() > 2 {
        let rbsp = strip_emulation_prevention(&sps[2..]);
        if rbsp.len() >= 13 {
            let max_sub_layers_minus1 = (rbsp[0] >> 1) & 0x07;
            temporal_id_nested = (rbsp[0] & 0x01) != 0;
            num_temporal_layers = max_sub_layers_minus1.saturating_add(1).min(7);
            profile_byte = rbsp[1];
            compat_flags.copy_from_slice(&rbsp[2..6]);
            constraint_flags.copy_from_slice(&rbsp[6..12]);
            level_idc = rbsp[12];
        }
    }

    let mut arrays: Vec<(u8, &[u8])> = Vec::with_capacity(3);
    if let Some(v) = vps
        && !v.is_empty()
    {
        arrays.push((32, v));
    }
    if !sps.is_empty() {
        arrays.push((33, sps));
    }
    if !pps.is_empty() {
        arrays.push((34, pps));
    }

    let mut out = Vec::with_capacity(64 + sps.len() + pps.len());
    out.push(1); // configurationVersion
    out.push(profile_byte);
    out.extend_from_slice(&compat_flags);
    out.extend_from_slice(&constraint_flags);
    out.push(level_idc);
    out.extend_from_slice(&0xF000u16.to_be_bytes()); // min_spatial_segmentation_idc = 0
    out.push(0xFC); // parallelismType = 0
    out.push(0xFD); // chromaFormat = 1 (4:2:0)
    out.push(0xF8); // bitDepthLumaMinus8 = 0 (8-bit)
    out.push(0xF8); // bitDepthChromaMinus8 = 0 (8-bit)
    out.extend_from_slice(&0u16.to_be_bytes()); // avgFrameRate = 0
    let flags_byte =
        ((num_temporal_layers & 0x07) << 3) | (u8::from(temporal_id_nested) << 2) | 0x03; // lengthSizeMinusOne = 3 (4 bytes)
    out.push(flags_byte);
    out.push(arrays.len() as u8);

    for (nal_type, nalu) in arrays {
        if let Ok(len) = u16::try_from(nalu.len()) {
            out.push(0x80 | (nal_type & 0x3F)); // array_completeness = 1
            out.extend_from_slice(&1u16.to_be_bytes());
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(nalu);
        }
    }
    out
}

fn build_av1c_record(seq_hdr_obu: &[u8], payload: &[u8]) -> Option<Vec<u8>> {
    if payload.len() < 3 {
        return None;
    }
    let seq_profile = (payload[0] >> 5) & 0x07;
    // Extract seq_level_idx[0] (5 bits) when reduced_still_picture_header is set or standard header:
    // Bit layout of sequence_header_obu:
    //   seq_profile: 3 bits (bits 0..3)
    //   still_picture: 1 bit (bit 3)
    //   reduced_still_picture_header: 1 bit (bit 4)
    let reduced = ((payload[0] >> 3) & 0x01) != 0;
    let (seq_level_idx_0, seq_tier_0) = if reduced {
        // Next 5 bits after bit 4: bits 5..10
        let level = ((payload[0] & 0x07) << 2) | ((payload[1] >> 6) & 0x03);
        (level & 0x1F, false)
    } else {
        // Default safe level 5.1 (13) when timing/operating_points flags vary in length.
        (13u8, false)
    };

    let mut out = Vec::with_capacity(4 + seq_hdr_obu.len());
    out.push(0b1000_0001); // marker = 1, version = 1
    out.push((seq_profile << 5) | (seq_level_idx_0 & 0x1F));
    // seq_tier_0 | high_bitdepth(0) | twelve_bit(0) | monochrome(0) | subsampling_x(1) | subsampling_y(1) | csp(0)
    out.push((u8::from(seq_tier_0) << 7) | 0b0000_1100);
    out.push(0x00); // initial_presentation_delay_present = 0
    out.extend_from_slice(seq_hdr_obu);
    Some(out)
}

fn decode_leb128(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0usize;
    for (i, &b) in bytes.iter().take(8).enumerate() {
        value |= ((b & 0x7F) as usize) << (i * 7);
        if (b & 0x80) == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

fn strip_emulation_prevention(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0u32;
    for &b in data {
        if zeros == 2 && b == 0x03 {
            zeros = 0;
            continue;
        }
        out.push(b);
        if b == 0 {
            zeros = zeros.saturating_add(1);
        } else {
            zeros = 0;
        }
    }
    out
}

/// CPU fallback converter from BGRA8 (possibly with row padding and different source size)
/// to tightly-packed NV12 (BT.709 limited range) at `dst_w x dst_h`.
pub fn bgra_to_nv12_scaled(
    src: &[u8],
    src_stride: usize,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    out_nv12: &mut Vec<u8>,
) {
    let dw = (dst_w & !1).max(2) as usize;
    let dh = (dst_h & !1).max(2) as usize;
    let sw = src_w.max(1) as usize;
    let sh = src_h.max(1) as usize;

    let y_size = dw * dh;
    let uv_size = dw * (dh / 2);
    out_nv12.resize(y_size + uv_size, 0);

    let (y_plane, uv_plane) = out_nv12.split_at_mut(y_size);

    for dy in 0..dh {
        let sy = ((dy * sh) / dh).min(sh - 1);
        let row_off = sy * src_stride;
        let y_row = &mut y_plane[dy * dw..(dy + 1) * dw];
        for (dx, y_dst) in y_row.iter_mut().enumerate() {
            let sx = ((dx * sw) / dw).min(sw - 1);
            let px = row_off + sx * 4;
            if px + 2 < src.len() {
                let b = src[px] as i32;
                let g = src[px + 1] as i32;
                let r = src[px + 2] as i32;
                // BT.709 limited-range Y = 16 + (47*R + 157*G + 16*B) / 256
                let y = 16 + ((47 * r + 157 * g + 16 * b + 128) >> 8);
                *y_dst = y.clamp(16, 235) as u8;
            } else {
                *y_dst = 16;
            }
        }
    }

    for uy in 0..(dh / 2) {
        let sy0 = (((uy * 2) * sh) / dh).min(sh - 1);
        let sy1 = (((uy * 2 + 1) * sh) / dh).min(sh - 1);
        let row0 = sy0 * src_stride;
        let row1 = sy1 * src_stride;
        let uv_row = &mut uv_plane[uy * dw..(uy + 1) * dw];
        for ux in 0..(dw / 2) {
            let sx0 = (((ux * 2) * sw) / dw).min(sw - 1);
            let sx1 = (((ux * 2 + 1) * sw) / dw).min(sw - 1);
            let coords = [
                row0 + sx0 * 4,
                row0 + sx1 * 4,
                row1 + sx0 * 4,
                row1 + sx1 * 4,
            ];
            let (mut r_sum, mut g_sum, mut b_sum) = (0i32, 0i32, 0i32);
            for p in coords {
                if p + 2 < src.len() {
                    b_sum += src[p] as i32;
                    g_sum += src[p + 1] as i32;
                    r_sum += src[p + 2] as i32;
                }
            }
            let r = r_sum >> 2;
            let g = g_sum >> 2;
            let b = b_sum >> 2;
            // BT.709 limited-range Cb/Cr (coefficients sum to 0 so neutral grays map to exact 128)
            let u = 128 + ((-26 * r - 86 * g + 112 * b + 128) >> 8);
            let v = 128 + ((112 * r - 102 * g - 10 * b + 128) >> 8);
            uv_row[ux * 2] = u.clamp(16, 240) as u8;
            uv_row[ux * 2 + 1] = v.clamp(16, 240) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_h264_annex_b_to_avcc_and_length_prefixed_sample() {
        let mut annex_b = Vec::new();
        // 4-byte start code + SPS (High profile 100, compat 0, level 42)
        annex_b.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x2A, 0xAC]);
        // 3-byte start code + PPS
        annex_b.extend_from_slice(&[0x00, 0x00, 0x01, 0x68, 0xEE, 0x3C, 0x80]);
        // 4-byte start code + IDR slice
        annex_b.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21, 0xA0]);

        let mut norm = BitstreamNormalizer::new(VideoCodec::H264);
        let unit = norm
            .process_sample(&annex_b, false)
            .expect("expected converted IDR unit");

        assert!(unit.is_keyframe);
        assert_eq!(
            &*unit.data,
            &[0x00, 0x00, 0x00, 0x05, 0x65, 0x88, 0x84, 0x21, 0xA0]
        );
        let cfg = unit.codec_config.expect("expected avcC config");
        assert_eq!(cfg[0], 1); // configurationVersion
        assert_eq!(cfg[1], 0x64); // High profile
        assert_eq!(cfg[2], 0x00);
        assert_eq!(cfg[3], 0x2A); // Level 4.2
        assert_eq!(cfg[4], 0xFF); // 4-byte lengths

        // Subsequent P-frame should not attach codec_config and not be keyframe.
        let p_frame = [0x00, 0x00, 0x01, 0x41, 0x9A, 0x22];
        let p_unit = norm
            .process_sample(&p_frame, false)
            .expect("expected P-frame");
        assert!(!p_unit.is_keyframe);
        assert!(p_unit.codec_config.is_none());
        assert_eq!(&*p_unit.data, &[0x00, 0x00, 0x00, 0x03, 0x41, 0x9A, 0x22]);
    }

    #[test]
    fn converts_hevc_annex_b_to_hvcc_with_sps_profile_tier_level() {
        // Real HEVC VPS/SPS/PPS from libheif test vector (Main profile, level 120)
        let vps: &[u8] = &[
            64, 1, 12, 1, 255, 255, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 120, 153, 138, 2,
            64,
        ];
        let sps: &[u8] = &[
            66, 1, 1, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 120, 160, 2, 128, 128, 53, 159,
        ];
        let pps: &[u8] = &[68, 1, 193, 114, 182, 98, 64];
        let idr: &[u8] = &[0x26, 0x01, 0xAF, 0x01, 0x02]; // NAL type 19 (IDR_W_RADL)

        let mut annex_b = Vec::new();
        for nal in [vps, sps, pps, idr] {
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(nal);
        }

        let mut norm = BitstreamNormalizer::new(VideoCodec::Hevc);
        let unit = norm
            .process_sample(&annex_b, false)
            .expect("expected HEVC IRAP unit");
        assert!(unit.is_keyframe);
        assert_eq!(&*unit.data, &[0, 0, 0, 5, 0x26, 0x01, 0xAF, 0x01, 0x02]);

        let hvcc = unit.codec_config.expect("expected hvcC config");
        assert_eq!(hvcc[0], 1); // configurationVersion
        assert_eq!(hvcc[1], 1); // Main profile
        assert_eq!(&hvcc[2..6], &[96, 0, 0, 0]);
        assert_eq!(&hvcc[6..12], &[144, 0, 0, 0, 0, 0]);
        assert_eq!(hvcc[12], 120); // level_idc = 120 (Level 4.0)
        assert_eq!(hvcc[22], 3); // 3 arrays (VPS, SPS, PPS)

        let mut hvcc_slice = &hvcc[..];
        let parsed = <mp4_atom::Hvcc as mp4_atom::Atom>::decode_body(&mut hvcc_slice)
            .expect("hvcC body must decode cleanly in mp4-atom");
        assert_eq!(parsed.general_profile_idc, 1);
        assert_eq!(parsed.general_level_idc, 120);
        assert_eq!(parsed.length_size_minus_one, 3);
        assert_eq!(parsed.arrays.len(), 3);
    }

    #[test]
    fn avcc_and_av1c_records_decode_in_mp4_atom() {
        let sps = [0x67, 0x64, 0x00, 0x2A, 0xAC, 0x24];
        let pps = [0x68, 0xEE, 0x3C, 0x80];
        let avcc = build_avcc_record(&sps, &pps).expect("avcC build");
        let mut avcc_slice = &avcc[..];
        let parsed_avcc = <mp4_atom::Avcc as mp4_atom::Atom>::decode_body(&mut avcc_slice)
            .expect("avcC body must decode cleanly in mp4-atom");
        assert_eq!(parsed_avcc.avc_profile_indication, 0x64);
        assert_eq!(parsed_avcc.avc_level_indication, 0x2A);
        assert_eq!(parsed_avcc.length_size, 4);
        assert_eq!(parsed_avcc.sequence_parameter_sets, vec![sps.to_vec()]);
        assert_eq!(parsed_avcc.picture_parameter_sets, vec![pps.to_vec()]);

        // Synthetic AV1 sequence header OBU (obu_type=1, obu_has_size_field=1, size=4)
        let av1_obu = [0x0A, 0x04, 0x08, 0x00, 0x00, 0x00];
        let mut norm = BitstreamNormalizer::new(VideoCodec::Av1);
        let unit = norm.process_sample(&av1_obu, true).expect("AV1 unit");
        let av1c = unit.codec_config.expect("av1C config");
        let mut av1c_slice = &av1c[..];
        let parsed_av1c = <mp4_atom::Av1c as mp4_atom::Atom>::decode_body(&mut av1c_slice)
            .expect("av1C body must decode cleanly in mp4-atom");
        assert_eq!(parsed_av1c.config_obus, av1_obu);
    }

    #[test]
    fn converts_bgra_to_nv12_with_scaling() {
        // 4x4 pure white BGRA frame -> 2x2 NV12 frame
        let src = vec![255u8; 4 * 4 * 4];
        let mut nv12 = Vec::new();
        bgra_to_nv12_scaled(&src, 4 * 4, 4, 4, 2, 2, &mut nv12);
        assert_eq!(nv12.len(), 2 * 2 + 2);
        assert!(nv12[..4].iter().all(|&y| y == 235));
        assert_eq!(nv12[4], 128);
        assert_eq!(nv12[5], 128);
    }
}
