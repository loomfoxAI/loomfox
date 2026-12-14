# How we would like patches made

## Size and scope of a fix
- Fix the whole class of bug where a shared helper exists (for example in `crates/loomfox-core/src/git.rs` or `fs.rs`), not only the reported call site, but do not refactor beyond that.

## Code style
- Never run `cargo fmt` or rustfmt: the repository has no rustfmt.toml and formatting would rewrite whole files. Match the surrounding code by hand.
- Comments explain why, in plain sentences, and only where the code is not obvious.
- The patch must pass `cargo clippy --workspace --all-targets --locked -- -D warnings`.

## Tests
- Add a regression test next to the code: a `#[cfg(test)]` module in the same file, or `crates/loomfox-cli/tests/cli.rs` for behaviour of the `loomfox` command. Tests must use a temporary `LOOMFOX_ROOT` and never start a real agent.

## Branch and commit message
- Against `main`. Subject line: one plain sentence saying what changed, no prefix.
