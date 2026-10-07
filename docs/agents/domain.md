# Domain documents

This repository has one domain: driving, observing and reporting on a Bevy app from a
script. Use a root `CONTEXT.md` glossary and `docs/adr/` for architectural decisions.

Before exploring the domain, read `CONTEXT.md` if it exists and the ADRs relevant to
the change. If `CONTEXT-MAP.md` exists, follow its references to the relevant contexts.
Proceed silently when domain documents do not exist. Create them when terms or
decisions are resolved through the `domain-modeling` skill.

Use glossary terms consistently in code, tests, issues, and documentation. If a new
term is needed, check whether an existing term already expresses it. Flag a proposed
change that conflicts with an accepted ADR before changing the decision.
