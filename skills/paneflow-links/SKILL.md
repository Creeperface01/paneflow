---
name: paneflow-links
description: Use when working inside a PaneFlow pane and the user hands you a Jira issue, you start working on a Jira issue, you open a pull request with gh pr create, or you are asked to work on, review or fix an existing pull request.
---

# PaneFlow links

PaneFlow shows the Jira issue and the pull request a Claude conversation works on in that pane's tab. Two MCP tools tell it which ones:

- `link_jira_issue` takes `key`: a Jira issue key such as `PROJ-123`, or its browse URL.
- `link_pull_request` takes `url`: a pull request URL such as `https://github.com/owner/repo/pull/123`.

They only change your own pane's tab, and linking the same issue or pull request twice is harmless.

## When to call

1. The user hands you a Jira issue, as a key or a URL: call `link_jira_issue` before you start.
2. You start working on a Jira issue, for example because the branch name or the task names one: call `link_jira_issue`.
3. You open a pull request with `gh pr create`: call `link_pull_request` with the URL it prints, right after it prints it.
4. You are asked to work on, review or fix an existing pull request: call `link_pull_request` with its URL.

## When not to call

- Do not call either tool for an issue or a pull request that is only mentioned in passing, such as one named in a commit log, a changelog or a comment.
- If a tool answers that no Claude conversation runs in this pane yet, do not retry it: PaneFlow has not registered this conversation, and calling again changes nothing.
- If a tool refuses a value, read the message, fix the value if you can, and move on. Never keep calling it in a loop.
