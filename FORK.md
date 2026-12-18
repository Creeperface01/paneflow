# PaneFlow fork

## What the fork changes

This fork shows Jan's six Claude Code status dots in the PaneFlow sidebar: 🔵 working, 🟡 waiting, 🟢 done, 🟣 background, 🔴 error, ⚪ new. The dots are read from the state files written by the `zed-thread-status` hook, in `${ZTS_STATE_DIR:-${TMPDIR:-/tmp}/zed-thread-status}`. The fork code lives in `crates/paneflow-fork/` and `src-app/src/app/sidebar/fork_dot.rs`. Every other change to upstream code is a hook point listed below. The fork never installs upstream updates. The design and the implementation plan are in `docs/fork/`.

## Hook points

| File | Function | Why |
|------|----------|-----|
| `Cargo.toml` | `[workspace] members` and `[workspace.dependencies]` | Register the fork crate |

## Rebase onto a new release

Base tag: v0.20.0

1. `git fetch upstream --tags`
2. `git rebase --onto <new-tag> <base tag> fork`, where `<base tag>` is the tag on the "Base tag" line above.
3. Fix any broken hook point.
4. Run the gate:
   - `cargo fmt --check`
   - `cargo clippy --workspace --all-targets --locked -- -D warnings`
   - `cargo nextest run --workspace --locked --profile ci`
5. Update the base tag line above to `<new-tag>`.

## Known upstream failures

None at v0.20.0.

## Troubleshooting

If the dots are missing, check `TMPDIR` and `ZTS_STATE_DIR` in PaneFlow's environment. PaneFlow's worker and the Claude processes must see the same state folder.
