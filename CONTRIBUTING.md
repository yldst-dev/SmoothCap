# Contributing to SmoothCap

Contributions that improve capture latency, hardware encoder coverage, audio stability, or UI responsiveness are welcome.

## Development Workflow

1. Fork the repository and create a feature branch from `main`.
2. Keep Clean Architecture boundaries intact:
   - Pure models, presets, and trait definitions belong in `smoothcap-domain`.
   - Container and bitstream muxing belong in `smoothcap-mux`.
   - Recording orchestration, frame pacing, audio mixing, and replay buffering belong in `smoothcap-engine`.
   - OS-specific capture, encoders, and low-level hooks belong in `smoothcap-platform`, `smoothcap-hook-win`, and `smoothcap-vk-layer`.
   - GPUI views and state binding belong in `smoothcap-app`.
3. Verify formatting, linting, and tests before opening a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

4. Open a pull request describing the motivation, architectural impact, and verification results.
