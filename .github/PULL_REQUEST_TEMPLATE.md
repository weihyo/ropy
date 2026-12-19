<!--
PR title follows the commit rules in .agents/skills/contribution-flow/SKILL.md:
imperative observable outcome, no Conventional Commits type: prefix, ~70 chars max.
Example: Keep clipboard history when capture fails
-->

## Summary

<!-- One or two sentences explaining what this PR does and why. -->

## Linked Issue

Closes #

<!-- See Contributions in AGENTS.md. If the user explicitly requested skipping the Issue, replace the closing reference with that request. -->

## Changes

<!-- List the concrete changes here. -->

## Testing

<!-- How did you verify the change? Commands, manual steps, screenshots, etc. -->

- [ ] New / updated tests cover the change

## Self-Check

- [ ] PR title describes the observable outcome and follows repository commit rules
- [ ] The selected gate passes locally: `scripts/precheck.sh`, or `scripts/precheck.sh --check --light` for Markdown and agent instructions only
- [ ] Branch is rebased onto the latest commit of the PR target branch and intermediate commits are squashed into clean, atomic commit(s) before merge
- [ ] No hardcoded user-facing strings — i18n keys added to all locale files
- [ ] Errors defined with `thiserror` (no manual `impl Display/Error`)
- [ ] `CHANGELOG.md` updated under `## Unreleased` for user-visible changes (or N/A)
- [ ] No unrelated changes mixed in
