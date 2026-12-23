use capture_system_or_process_audio::{
    ByteOrder, CaptureManager, CaptureTarget, Channel, DefaultDeviceMode, DiscoveryQuery,
    DitherMode, Format, Layout, MixerConfig, OutputConverterConfig, PermissionPolicy, SampleType,
    Stop, discover_query, request,
};
use parking_lot::Mutex;
use smoothcap_domain::{AudioConfig, AudioDeviceInfo};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const MAX_CAPTURE_RING_SAMPLES: usize = 24_576;

pub struct AudioCaptureRings {
    pub system: Mutex<VecDeque<f32>>,
    pub mic: Mutex<VecDeque<f32>>,
}

impl AudioCaptureRings {
    pub fn new() -> Self {
        Self {
            system: Mutex::new(VecDeque::with_capacity(MAX_CAPTURE_RING_SAMPLES)),
            mic: Mutex::new(VecDeque::with_capacity(MAX_CAPTURE_RING_SAMPLES)),
        }
    }

    pub fn push_system(&self, samples: &[f32]) {
        push_bounded(&self.system, samples);
    }

    pub fn push_mic(&self, samples: &[f32]) {
        push_bounded(&self.mic, samples);
    }

    pub fn pop_system_chunk(&self, count: usize, out: &mut Vec<f32>) {
        pop_with_drift_guard(&self.system, count, out);
    }

    pub fn pop_mic_chunk(&self, count: usize, out: &mut Vec<f32>) {
        pop_with_drift_guard(&self.mic, count, out);
    }
}

impl Default for AudioCaptureRings {
    fn default() -> Self {
        Self::new()
    }
}

fn push_bounded(ring: &Mutex<VecDeque<f32>>, samples: &[f32]) {
    if samples.is_empty() {
        return;
    }
    let mut guard = ring.lock();
    let total = guard.len() + samples.len();
    if total > MAX_CAPTURE_RING_SAMPLES {
        let drop_n = total - MAX_CAPTURE_RING_SAMPLES;
        let actual_drop = drop_n.min(guard.len());
        guard.drain(..actual_drop);
    }
    guard.extend(samples.iter().copied());
}

fn pop_with_drift_guard(ring: &Mutex<VecDeque<f32>>, count: usize, out: &mut Vec<f32>) {
    out.clear();
    out.reserve(count);
    let mut guard = ring.lock();
    let max_drift_samples = count * 6;
    let target_buffered = count * 2;
    if guard.len() > max_drift_samples {
        let excess = guard.len() - target_buffered;
        let aligned_excess = excess & !1;
        guard.drain(..aligned_excess);
    }
    let take = count.min(guard.len());
    for _ in 0..take {
        if let Some(s) = guard.pop_front() {
            out.push(s);
        }
    }
    if out.len() < count {
        out.resize(count, 0.0);
    }
}

pub fn soft_clip(sample: f32) -> f32 {
    if !sample.is_finite() {
        return 0.0;
    }
    let abs = sample.abs();
    if abs <= 0.92 {
        sample
    } else {
        let excess = (abs - 0.92) / 0.08;
        let shaped = 0.92 + 0.08 * excess.tanh();
        shaped.copysign(sample).clamp(-1.0, 1.0)
    }
}

pub struct AudioMonitorEngine {
    system_running: Arc<AtomicBool>,
    mic_running: Arc<AtomicBool>,
    system_active: Arc<AtomicBool>,
    mic_active: Arc<AtomicBool>,
    system_peak: Arc<AtomicU32>,
    mic_peak: Arc<AtomicU32>,
    system_volume: Arc<AtomicU32>,
    mic_volume: Arc<AtomicU32>,
    system_muted: Arc<AtomicBool>,
    mic_muted: Arc<AtomicBool>,
    sink_attached: Arc<AtomicBool>,
    capture_sink: Arc<Mutex<Option<Arc<AudioCaptureRings>>>>,
    last_mic_device_id: Option<String>,
    system_worker: Option<JoinHandle<()>>,
    mic_worker: Option<JoinHandle<()>>,
}

impl AudioMonitorEngine {
    pub fn new(initial: &AudioConfig) -> Self {
        Self {
            system_running: Arc::new(AtomicBool::new(false)),
            mic_running: Arc::new(AtomicBool::new(false)),
            system_active: Arc::new(AtomicBool::new(false)),
            mic_active: Arc::new(AtomicBool::new(false)),
            system_peak: Arc::new(AtomicU32::new(0)),
            mic_peak: Arc::new(AtomicU32::new(0)),
            system_volume: Arc::new(AtomicU32::new(
                initial.system_volume.clamp(0.0, 1.0).to_bits(),
            )),
            mic_volume: Arc::new(AtomicU32::new(initial.mic_volume.clamp(0.0, 1.0).to_bits())),
            system_muted: Arc::new(AtomicBool::new(initial.system_muted)),
            mic_muted: Arc::new(AtomicBool::new(initial.mic_muted)),
            sink_attached: Arc::new(AtomicBool::new(false)),
            capture_sink: Arc::new(Mutex::new(None)),
            last_mic_device_id: initial.mic_device_id.clone(),
            system_worker: None,
            mic_worker: None,
        }
    }

    pub fn list_microphones() -> Vec<AudioDeviceInfo> {
        let mut devices = vec![AudioDeviceInfo {
            id: "default".to_string(),
            name: "기본 마이크 (자동)".to_string(),
            is_default: true,
        }];
        if let Ok(catalog) = discover_query(&DiscoveryQuery::default()) {
            for target in &catalog.input_devices {
                let name = target
                    .name()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "오디오 입력 장치".to_string());
                let id = target.logical_id().to_string();
                if !devices.iter().any(|d| d.id == id) {
                    devices.push(AudioDeviceInfo {
                        id,
                        name,
                        is_default: false,
                    });
                }
            }
        }
        devices
    }

    pub fn apply_config(&self, cfg: &AudioConfig) {
        self.system_volume.store(
            cfg.system_volume.clamp(0.0, 1.0).to_bits(),
            Ordering::Relaxed,
        );
        self.mic_volume
            .store(cfg.mic_volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.system_muted.store(cfg.system_muted, Ordering::Relaxed);
        self.mic_muted.store(cfg.mic_muted, Ordering::Relaxed);
    }

    pub fn system_peak(&self) -> f32 {
        f32::from_bits(self.system_peak.load(Ordering::Relaxed))
    }

    pub fn mic_peak(&self) -> f32 {
        f32::from_bits(self.mic_peak.load(Ordering::Relaxed))
    }

    pub fn system_peak_handle(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.system_peak)
    }

    pub fn mic_peak_handle(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.mic_peak)
    }

    pub fn attach_capture_sink(&self, rings: Arc<AudioCaptureRings>) {
        *self.capture_sink.lock() = Some(rings);
        self.sink_attached.store(true, Ordering::Release);
    }

    pub fn detach_capture_sink(&self) {
        self.sink_attached.store(false, Ordering::Release);
        *self.capture_sink.lock() = None;
    }

    pub fn ensure_capture_ready(&mut self) {
        if !self.system_active.load(Ordering::Relaxed)
            && self
                .system_worker
                .as_ref()
                .is_none_or(JoinHandle::is_finished)
        {
            if let Some(h) = self.system_worker.take() {
                let _ = h.join();
            }
            self.system_running.store(false, Ordering::SeqCst);
            self.spawn_system_worker(PermissionPolicy::AutoRequest);
        }

        if !self.mic_active.load(Ordering::Relaxed)
            && self.mic_worker.as_ref().is_none_or(JoinHandle::is_finished)
        {
            if let Some(h) = self.mic_worker.take() {
                let _ = h.join();
            }
            self.mic_running.store(false, Ordering::SeqCst);
            let mic_id = self.last_mic_device_id.clone();
            self.spawn_mic_worker(mic_id, PermissionPolicy::AutoRequest);
        }
    }

    pub fn start_monitoring(&mut self, mic_device_id: Option<String>) {
        self.last_mic_device_id = mic_device_id.clone();
        self.spawn_system_worker(PermissionPolicy::CheckOnly);
        self.spawn_mic_worker(mic_device_id, PermissionPolicy::CheckOnly);
    }

    pub fn restart_mic_monitoring(&mut self, mic_device_id: Option<String>) {
        self.stop_mic_monitoring();
        self.last_mic_device_id = mic_device_id.clone();
        self.spawn_mic_worker(mic_device_id, PermissionPolicy::CheckOnly);
    }

    fn spawn_system_worker(&mut self, policy: PermissionPolicy) {
        if self.system_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let sys_running = Arc::clone(&self.system_running);
        let sys_active = Arc::clone(&self.system_active);
        let sys_peak = Arc::clone(&self.system_peak);
        let sys_vol = Arc::clone(&self.system_volume);
        let sys_muted = Arc::clone(&self.system_muted);
        let sys_attached = Arc::clone(&self.sink_attached);
        let sys_sink = Arc::clone(&self.capture_sink);
        self.system_worker = Some(thread::spawn(move || {
            let target = CaptureTarget::default_output(DefaultDeviceMode::Follow);
            run_capture_loop(
                target,
                policy,
                true,
                sys_running,
                sys_active,
                sys_peak,
                sys_vol,
                sys_muted,
                sys_attached,
                sys_sink,
            );
        }));
    }

    fn spawn_mic_worker(&mut self, mic_device_id: Option<String>, policy: PermissionPolicy) {
        if self.mic_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let mic_running = Arc::clone(&self.mic_running);
        let mic_active = Arc::clone(&self.mic_active);
        let mic_peak = Arc::clone(&self.mic_peak);
        let mic_vol = Arc::clone(&self.mic_volume);
        let mic_muted = Arc::clone(&self.mic_muted);
        let mic_attached = Arc::clone(&self.sink_attached);
        let mic_sink = Arc::clone(&self.capture_sink);
        self.mic_worker = Some(thread::spawn(move || {
            let target = resolve_mic_target(mic_device_id.as_deref());
            run_capture_loop(
                target,
                policy,
                false,
                mic_running,
                mic_active,
                mic_peak,
                mic_vol,
                mic_muted,
                mic_attached,
                mic_sink,
            );
        }));
    }

    fn stop_mic_monitoring(&mut self) {
        self.mic_running.store(false, Ordering::SeqCst);
        if let Some(h) = self.mic_worker.take() {
            let _ = h.join();
        }
        self.mic_active.store(false, Ordering::Relaxed);
        self.mic_peak.store(0.0f32.to_bits(), Ordering::Relaxed);
    }

    pub fn stop_monitoring(&mut self) {
        self.system_running.store(false, Ordering::SeqCst);
        self.mic_running.store(false, Ordering::SeqCst);
        if let Some(h) = self.system_worker.take() {
            let _ = h.join();
        }
        if let Some(h) = self.mic_worker.take() {
            let _ = h.join();
        }
        self.system_active.store(false, Ordering::Relaxed);
        self.mic_active.store(false, Ordering::Relaxed);
        self.system_peak.store(0.0f32.to_bits(), Ordering::Relaxed);
        self.mic_peak.store(0.0f32.to_bits(), Ordering::Relaxed);
    }
}

impl Drop for AudioMonitorEngine {
    fn drop(&mut self) {
        self.stop_monitoring();
    }
}

fn resolve_mic_target(device_id: Option<&str>) -> CaptureTarget {
    if let Some(id) = device_id
        && id != "default"
        && !id.is_empty()
        && let Ok(catalog) = discover_query(&DiscoveryQuery::default())
        && let Some(found) = catalog
            .input_devices
            .into_iter()
            .find(|t| t.logical_id() == id)
    {
        return found;
    }
    CaptureTarget::microphone(DefaultDeviceMode::Follow)
}

#[allow(clippy::too_many_arguments)]
fn run_capture_loop(
    target: CaptureTarget,
    policy: PermissionPolicy,
    is_system: bool,
    running: Arc<AtomicBool>,
    active_flag: Arc<AtomicBool>,
    peak_out: Arc<AtomicU32>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    sink_attached: Arc<AtomicBool>,
    capture_sink: Arc<Mutex<Option<Arc<AudioCaptureRings>>>>,
) {
    let Ok(stereo_f32) = Format::new(
        SampleType::F32,
        ByteOrder::Little,
        48_000,
        2,
        Layout::Known(Arc::from([Channel::FrontLeft, Channel::FrontRight])),
    ) else {
        return;
    };

    let req = request(vec![target])
        .with_permission_policy(policy)
        .with_mixer_config(MixerConfig {
            silence_on_idle: true,
            ..MixerConfig::default()
        })
        .with_output_converter(Some(OutputConverterConfig::new(
            stereo_f32,
            DitherMode::None,
        )));

    let Ok(mut manager) = CaptureManager::open(req) else {
        return;
    };

    let Some(fmt) = manager.output_format().cloned() else {
        manager.stop(Stop::Drain);
        return;
    };
    active_flag.store(true, Ordering::Relaxed);

    let mut pcm_buf = vec![0u8; 960 * fmt.bytes_per_frame().max(8)];
    let mut scaled_samples = Vec::with_capacity(960 * 2);
    let mut smoothed = 0.0f32;

    while running.load(Ordering::Relaxed) {
        match manager.read_into(&mut pcm_buf, 960, Duration::from_millis(40)) {
            Ok(res) if res.frames > 0 => {
                let byte_len = (res.frames * fmt.bytes_per_frame()).min(pcm_buf.len());
                let is_muted = muted.load(Ordering::Relaxed);
                let gain = if is_muted {
                    0.0
                } else {
                    f32::from_bits(volume_bits.load(Ordering::Relaxed))
                };

                if is_muted || gain <= 0.0001 {
                    smoothed = 0.0;
                    peak_out.store(0.0f32.to_bits(), Ordering::Relaxed);
                    if sink_attached.load(Ordering::Acquire)
                        && let Some(rings) = capture_sink.lock().as_ref().cloned()
                    {
                        let sample_count = byte_len / 4;
                        scaled_samples.clear();
                        scaled_samples.resize(sample_count, 0.0);
                        if is_system {
                            rings.push_system(&scaled_samples);
                        } else {
                            rings.push_mic(&scaled_samples);
                        }
                    }
                    continue;
                }

                let raw_peak = compute_f32_peak(&pcm_buf[..byte_len]);
                let scaled_peak = (raw_peak * gain * 1.8).clamp(0.0, 1.0);
                smoothed = if scaled_peak > smoothed {
                    scaled_peak
                } else {
                    smoothed * 0.82
                };
                peak_out.store(smoothed.to_bits(), Ordering::Relaxed);

                if sink_attached.load(Ordering::Acquire)
                    && let Some(rings) = capture_sink.lock().as_ref().cloned()
                {
                    scaled_samples.clear();
                    for chunk in pcm_buf[..byte_len].as_chunks::<4>().0 {
                        let s = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                        let val = if s.is_finite() {
                            (s * gain).clamp(-1.0, 1.0)
                        } else {
                            0.0
                        };
                        scaled_samples.push(val);
                    }
                    if is_system {
                        rings.push_system(&scaled_samples);
                    } else {
                        rings.push_mic(&scaled_samples);
                    }
                }
            }
            _ => {
                smoothed *= 0.78;
                peak_out.store(smoothed.to_bits(), Ordering::Relaxed);
            }
        }
    }

    active_flag.store(false, Ordering::Relaxed);
    manager.stop(Stop::Drain);
    manager.wait_cleanup(Duration::from_millis(400));
}

pub fn compute_f32_peak(bytes: &[u8]) -> f32 {
    let mut max_abs = 0.0f32;
    for chunk in bytes.as_chunks::<4>().0 {
        let sample = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if sample.is_finite() {
            let a = sample.abs();
            if a > max_abs {
                max_abs = a;
            }
        }
    }
    max_abs.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_peak_from_little_endian_f32_samples() {
        let mut bytes = Vec::new();
        for s in [0.1f32, -0.75f32, 0.4f32, f32::NAN] {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        let peak = compute_f32_peak(&bytes);
        assert!((peak - 0.75).abs() < 0.0001);
    }

    #[test]
    fn soft_clips_hot_mixed_audio_without_nan() {
        assert!((soft_clip(0.5) - 0.5).abs() < 1e-6);
        assert!(soft_clip(1.8) <= 1.0 && soft_clip(1.8) > 0.92);
        assert!(soft_clip(-1.8) >= -1.0 && soft_clip(-1.8) < -0.92);
        assert_eq!(soft_clip(f32::NAN), 0.0);
    }

    #[test]
    fn ring_buffers_pad_silence_and_trim_drift() {
        let rings = AudioCaptureRings::new();
        let mut out = Vec::new();
        rings.pop_system_chunk(16, &mut out);
        assert_eq!(out.len(), 16);
        assert!(out.iter().all(|&x| x == 0.0));

        let big = vec![0.25f32; 20_000];
        rings.push_mic(&big);
        rings.pop_mic_chunk(2048, &mut out);
        assert_eq!(out.len(), 2048);
        assert!((out[0] - 0.25).abs() < 1e-6);
    }
}
