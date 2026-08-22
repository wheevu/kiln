# Kiln

Kiln is a reproducible experiment runner for systems software.

The current implementation target is a local Rust CLI that loads TOML experiments, expands deterministic run matrices, executes native commands, captures provenance and artifacts, resumes interrupted campaigns, and compares results.

## Development

```bash
cargo test --workspace
cargo run -p kiln-cli -- --help
```

Kiln is under active development.
The v0.1 command and storage formats are not stable yet.
