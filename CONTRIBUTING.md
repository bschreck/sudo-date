# Contributing

Thanks for your interest in sudo.date.

- Open an issue before a large change so we can agree on the approach.
- Keep pull requests small and focused, with tests for new behaviour.
- Run `cargo fmt --all`, `cargo clippy --workspace` and `cargo test --workspace` before you push. If you change the
  studio, run `cd studio && uv run pytest` too.
- Never commit secrets, real people's data or real users' agents. Use example.com addresses, 555 phone numbers and
  made-up characters in tests and fixtures.
- By contributing you agree that your code is licensed under the MIT License and your art under CC BY 4.0, as in
  LICENSE.

Security problems go through SECURITY.md, not public issues.
