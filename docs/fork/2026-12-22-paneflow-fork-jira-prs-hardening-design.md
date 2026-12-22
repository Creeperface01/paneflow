# Jira issues and pull requests: security hardening

Approved by Jan on 2026-12-22, from the security reviews of the merged feature
(`docs/fork/2026-12-21-paneflow-fork-jira-prs-design.md`, merged at `c786db72`).

## Why

Claude's text and Jira text are untrusted. A tricked Claude can call `link_pull_request` with any
URL or write files the app reads, and a Jira summary can carry text a person cannot see. Five gaps
let that reach somewhere it should not: another website, another person's pull request, the
environment token, Claude's first message, or the screen while the token is typed.

## Goals

1. **Pull request links only on trusted GitHub hosts.** `github.com` always, plus every host the
   user's `gh` is logged into (the top-level keys of gh's `hosts.yml`) and `GH_HOST` when set,
   for PaneFlow's own environment and for each Space's `GH_CONFIG_DIR`. Everything else is
   refused wherever a PR URL enters: Claude's `fork.link`, `gh` output, and `links.json` on load.
2. **The environment token is bound to its site.** `PANEFLOW_JIRA_API_TOKEN` is used only when
   `PANEFLOW_JIRA_SITE`, captured at launch, names the same site as Settings > Jira. Otherwise it
   is ignored, the keychain token for the saved site is used as usual, and the settings section says
   why.
3. **Branch lookups keep only the user's own pull requests.** A row from `gh pr list --head
   <branch>` is kept only when its head repository's owner is the owner of the remote the branch
   pushes to. When that owner cannot be found, only rows from the base repository itself are kept.
4. **No invisible characters reach the screen or Claude.** The cleaner strips every Unicode
   default-ignorable code point, not a short list, and the first message is filtered again after
   the template is filled.
5. **The token is masked while typed.** The Settings > Jira token field draws `*` for its content,
   reports only the stars to accessibility and input-method queries, and refuses copy and cut.

## Non-goals

A GitHub Enterprise setting of its own; a second credential store; masking any field other than the
token; changing how links are shown.

## Approaches

- **Trusted hosts.** (a) `github.com` only: simplest, but drops GitHub Enterprise, which the
  original design allowed. (b) A host list in Settings: one more setting to keep in sync with `gh`.
  (c) The hosts `gh` is logged into: no new setting, and `gh` can only authenticate there anyway.
  Chosen: (c), as proposed to Jan.
- **Environment token.** (a) Drop the env token: breaks the documented headless path. (b) Bind it
  to `PANEFLOW_JIRA_SITE`: one more variable for env users. Chosen: (b).
- **Cross-repository PRs.** (a) Drop every cross-repository row: also drops the user's own PRs from
  a fork to upstream. (b) Compare the head owner with the push remote's owner. Chosen: (b), with (a)
  as the fallback when the owner is unknown.
- **Masking.** (a) A separate password widget: duplicates the editor. (b) A `masked` mode on the
  shared `TextInput` that draws one ASCII `*` per byte, so every byte offset the widget already uses
  maps to the same offset in the drawn text. Chosen: (b) *(my call)*.

## Left to the builder

Names of private helpers, the exact notice layout in Settings, and test fixtures.
