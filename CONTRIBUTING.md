# Contributing to TermOS

Thank you for your interest in contributing to **TermOS**!

## Development Setup

1. Install Rust (1.85+): https://rustup.rs/
2. Clone the repository and run the test suite:

```bash
git clone https://github.com/mhosseinab/termos.git
cd termos
cargo test
cargo clippy --all-targets -- -D warnings
cargo run
```

## Pull Request Guidelines

- Keep changes focused and well-scoped.
- Ensure all unit tests pass (`cargo test`) and there are zero Clippy warnings (`cargo clippy --all-targets -- -D warnings`).
- Format code with `cargo fmt`.
- Add unit tests for new parsing, configuration, or Store logic where appropriate.
- Avoid introducing unnecessary external runtime dependencies — TermOS aims to stay a fast, self-contained Rust binary.
