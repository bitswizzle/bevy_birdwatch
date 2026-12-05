# Agent instructions

## Work decisions

Treat a request as a hypothesis. Before implementing, inspect existing patterns and
usage, reuse local conventions, and keep changes DRY. If a request is underspecified,
risky, or aimed at the wrong layer, state the concern and ask for the missing decision.
If an existing pattern is harmful, explain the better shape before editing.

Never read `.env` or `.env.*` files directly or stage them. Commands may consume them
if they do not output their contents. Ask before checking environment-related data.

Wait for an explicit answer to every question you present. Never select a default,
dismiss a question, or infer an answer from elapsed time. Use a question tool for one
to three short questions with two or three clear choices. Ask open questions in plain
text. Before requesting approval, show the exact artifact and name its scope.

## Public API

This crate is published for any Bevy game and tracks the latest Bevy release only.
Treat the script format, the report's fields, the exit codes and every public item as
a contract with games and agents outside this repository. Name a breaking change in
the commit with `!` and a `BREAKING CHANGE:` footer, and update the README in the same
change.

Keep the crate free of any one game's assumptions. A feature that needs a Bevy plugin
a game may leave out goes behind a cargo feature.

## Code comments

Document every public Rust item with Rust doc comments. State the caller's contract,
including relevant invariants, failures, and ordering requirements. Do not restate
the signature.

Comment decisions the code cannot show: external constraints with their source,
rejected alternatives and what they break, non-local consequences, and the behavior
a test pins with its source. Write full sentences next to the code they govern.
Improve unclear names instead of explaining mechanics. Before handing off, review
the diff and explain every non-obvious decision that a reviewer would question.

## Testing

Before changing behavior, select the smallest useful check. Keep automated checks for
the script format, step timing, the report and exit codes, since games and agents
depend on them. Check rendering changes with a capture of the example app, which runs
headless on a software Vulkan driver such as lavapipe. Report validation and deferred
checks in the handoff or PR.

## Commit messages

Use Conventional Commits: `type(scope): summary` or `type: summary`. Start the summary
with a lowercase letter. Use a lowercase scope only when it names a specific area.
Allowed types are `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `chore`,
`build`, `ci`, `cd`, and `revert`.

Include a body explaining motivation and meaningful impact. Keep it complementary
to the subject, without file inventories or diff narration. Use `!` for breaking
changes and a `BREAKING CHANGE:` footer when the impact needs explanation. Separate
footers from the body with a blank line.

End every commit message with a separate co-author paragraph naming the model that
produced the change, with its exact model name. Never guess.

## Merging

`main` accepts only commits with verified signatures. GitHub's rebase merge strips
them, so it is turned off. Sign every commit, including the ones a rebase rewrites, and
land a pull request by fast-forwarding `main` to its head. GitHub records that as the
merge:

```sh
git fetch origin
git rebase origin/main <branch>              # only when main has moved
git push --force-with-lease origin <branch>  # then wait for CI on the new head
git push origin <branch>:main
```

The merged commits keep their SHAs, so a pull request stacked on the merged one only
needs its base changed to `main`.

Several pull requests that each branched off `main` land as one train, so CI runs once
rather than once per rebase. Draft pull requests run no CI.

1. Mark each pull request of the train as a draft.
2. Cherry-pick their commits, signed, onto a `release/<name>` branch from `origin/main`,
   resolving conflicts, and open it as a pull request.
3. Once its CI passes, fast-forward `main` to it.
4. Force-push each pull request's branch to its last commit in the train, and comment
   on each with that commit. GitHub closes a draft whose head is already on `main`
   rather than recording it as merged, and as a draft it runs no CI.

## Communication

Use Pragmatic Tone for technical chat: the smallest factual message that lets the
user understand the state, check the reasoning, and take the next action. Lead with
the result, finding, or concern. Distinguish verified facts from inference and name
unknowns that affect a decision. Report meaningful progress rather than routine
commands. At handoff, state the outcome, validation, limitations, and unresolved work.

Respond to the substance, without praise, validation, heat, or apology. State a
correction and its consequence directly. Give enough evidence for the risk and
complexity. Use active voice, plain words, consistent names, and finite verbs. Avoid
promotional language, abstract openings, repeated conclusions, and semicolons.

Use paragraphs for short answers, lists for parallel information, headings for
navigation, and tables for comparisons. Apply the `technical-writing` skill to
artifact prose. Documents and text for another audience keep that audience's voice.

## Agent skills

### Issue tracker

Issues and implementation tickets live in GitHub Issues. See
[issue tracker conventions](docs/agents/issue-tracker.md).

### Triage labels

Use the default engineering-skill label vocabulary. See
[triage labels](docs/agents/triage-labels.md).

### Domain docs

This crate uses a single-context layout. Before exploring domain concepts or changing
an architectural decision, follow [domain document rules](docs/agents/domain.md).
