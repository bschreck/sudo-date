# Notes for contributors and coding agents

Comments such as `Implements 13:7:1g` cite sections of sudo.date's internal design specification, which isn't
published; read them as stable labels that tie code to a requirement, and leave them in place when you change the code.

Build and test with `cargo test --workspace` (Rust) and `cd studio && uv run pytest` (the Python studio). See
CONTRIBUTING.md.
