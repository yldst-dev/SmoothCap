use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DomainError {
    #[error("프레임레이트는 15에서 480 사이여야 합니다 (입력값: {0})")]
    InvalidFrameRate(u32),
    #[error("해상도는 320x240 이상 7680x4320 이하의 짝수여야 합니다 (입력값: {0}x{1})")]
    InvalidResolution(u32, u32),
    #[error("비트레이트는 {min} Mbps에서 {max} Mbps 사이여야 합니다 (입력값: {actual} Mbps)")]
    InvalidBitrate { min: u32, max: u32, actual: u32 },
    #[error("리플레이 버퍼 시간은 15초에서 1200초 사이여야 합니다 (입력값: {0}초)")]
    InvalidReplayDuration(u32),
    #[error("CQP 품질 값은 0에서 51 사이여야 합니다 (입력값: {0})")]
    InvalidCqp(u8),
    #[error("유효하지 않은 저장 경로입니다: {0}")]
    InvalidOutputPath(String),
    #[error("안티치트 보호 프로세스({0})가 감지되어 저수준 후킹이 차단되었습니다")]
    AntiCheatBlocked(String),
    #[error("캡처 권한이 필요합니다: {0}")]
    PermissionDenied(String),
    #[error("지원하지 않는 하드웨어 또는 백엔드입니다: {0}")]
    UnsupportedHardware(String),
    #[error("내부 엔진 오류: {0}")]
    Engine(String),
}
