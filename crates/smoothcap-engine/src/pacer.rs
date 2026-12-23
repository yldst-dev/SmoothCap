use smoothcap_domain::FramePacingMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaceDecision {
    Encode { pts_us: u64, duration_us: u64 },
    DropTooEarly,
}

#[derive(Debug, Clone)]
pub struct FramePacer {
    target_fps: u32,
    mode: FramePacingMode,
    frame_interval_us: u64,
    first_source_pts_us: Option<u64>,
    last_emitted_source_pts_us: Option<u64>,
    next_cfr_index: u64,
}

impl FramePacer {
    pub fn new(target_fps: u32, mode: FramePacingMode) -> Self {
        let clamped_fps = target_fps.clamp(15, 480);
        Self {
            target_fps: clamped_fps,
            mode,
            frame_interval_us: 1_000_000 / clamped_fps as u64,
            first_source_pts_us: None,
            last_emitted_source_pts_us: None,
            next_cfr_index: 0,
        }
    }

    pub fn target_fps(&self) -> u32 {
        self.target_fps
    }

    pub fn frame_interval_us(&self) -> u64 {
        self.frame_interval_us
    }

    pub fn pace(&mut self, source_pts_us: u64) -> PaceDecision {
        let base = *self.first_source_pts_us.get_or_insert(source_pts_us);
        let rel_us = source_pts_us.saturating_sub(base);

        match self.mode {
            FramePacingMode::VariableFrameRate => {
                let prev = self.last_emitted_source_pts_us.unwrap_or(0);
                let delta = if self.next_cfr_index == 0 {
                    self.frame_interval_us
                } else {
                    rel_us.saturating_sub(prev).max(1_000)
                };
                self.last_emitted_source_pts_us = Some(rel_us);
                self.next_cfr_index += 1;
                PaceDecision::Encode {
                    pts_us: rel_us,
                    duration_us: delta,
                }
            }
            FramePacingMode::ConstantFrameRate => {
                let target_slot_us = (self.next_cfr_index * 1_000_000) / self.target_fps as u64;
                let tolerance_us = self.frame_interval_us / 4;
                if self.next_cfr_index > 0 && rel_us + tolerance_us < target_slot_us {
                    return PaceDecision::DropTooEarly;
                }
                let slot_index = if rel_us > target_slot_us + self.frame_interval_us {
                    (rel_us * self.target_fps as u64) / 1_000_000
                } else {
                    self.next_cfr_index
                };
                let pts_us = (slot_index * 1_000_000) / self.target_fps as u64;
                let next_pts_us = ((slot_index + 1) * 1_000_000) / self.target_fps as u64;
                let duration_us = next_pts_us.saturating_sub(pts_us).max(1);
                self.next_cfr_index = slot_index + 1;
                self.last_emitted_source_pts_us = Some(rel_us);
                PaceDecision::Encode {
                    pts_us,
                    duration_us,
                }
            }
        }
    }

    pub fn reset(&mut self) {
        self.first_source_pts_us = None;
        self.last_emitted_source_pts_us = None;
        self.next_cfr_index = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paces_240fps_cfr_and_drops_excess_frames() {
        let mut pacer = FramePacer::new(240, FramePacingMode::ConstantFrameRate);
        assert!(matches!(
            pacer.pace(1_000_000),
            PaceDecision::Encode { pts_us: 0, .. }
        ));
        assert_eq!(pacer.pace(1_001_000), PaceDecision::DropTooEarly);
        assert!(matches!(pacer.pace(1_004_166), PaceDecision::Encode { .. }));
    }

    #[test]
    fn passes_vfr_timestamps_monotonically() {
        let mut pacer = FramePacer::new(120, FramePacingMode::VariableFrameRate);
        assert!(matches!(
            pacer.pace(10_000),
            PaceDecision::Encode { pts_us: 0, .. }
        ));
        assert!(matches!(
            pacer.pace(21_000),
            PaceDecision::Encode {
                pts_us: 11_000,
                duration_us: 11_000
            }
        ));
    }
}
