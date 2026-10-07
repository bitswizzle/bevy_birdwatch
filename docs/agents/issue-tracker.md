# Issue tracker: GitHub

Issues and specifications live in this repository's GitHub Issues. Use the `gh` CLI
and infer the repository from the Git remote. Pull requests are not a triage request
surface.

## Operations

- Create issues with `gh issue create`. Write multiline text to a temporary file and
  pass `--body-file`.
- Read an issue with `gh issue view <number> --comments`, including its labels.
- List issues with `gh issue list` and filter by the relevant labels and state.
- Comment with `gh issue comment`, using `--body-file` for multiline text.
- Apply or remove labels with `gh issue edit`.
- Close issues with `gh issue close` after completing their requested work.

When a skill asks to publish to the issue tracker, create a GitHub issue. Apply
`ready-for-agent` to implementation tickets that are fully specified and unblocked.

## Dependencies

Create blockers first. Use GitHub's native issue dependencies through the
`repos/<owner>/<repo>/issues/<number>/dependencies/blocked_by` endpoint. Supply the
blocker's numeric database ID from the GitHub API, not its issue number or node ID.
If native dependencies are unavailable, add `Blocked by: #<number>` to the issue body.
A ticket is unblocked only when all blocking issues are closed.

When a workflow calls for parent and child tickets, use GitHub sub-issues. If they
are unavailable, use a task list in the parent and a `Part of #<number>` reference in
each child. Publishing children does not authorize closing their parent.
