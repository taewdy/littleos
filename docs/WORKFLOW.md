# How we work

LittleOS is a small community project. Keep coordination lightweight, transparent and accessible to people and coding agents. GitHub is our single source of truth; no mandatory external project management tools.

## Where things belong

| Information | Canonical home |
| --- | --- |
| Philosophy and product direction | docs/MANIFESTO.md, docs/VISION.md |
| Raw ideas, feedback and questions | GitHub Discussions (when enabled) |
| Agreed product behaviour | docs/requirements/ |
| Significant feature proposals | docs/rfcs/ |
| Technical decisions | docs/adr/ |
| Technical specifications | docs/architecture/ |
| Upstream research | docs/reference/ |
| Actionable work and bugs | GitHub Issues |
| Work status and prioritisation | GitHub Projects (when enabled) |
| Release scope | GitHub Milestones and docs/ROADMAP.md |

Until Discussions is enabled, use an issue labelled idea (create the label if necessary). Until Projects is enabled, use issue state and milestones. Do not mirror changing task status in Markdown. Markdown records durable knowledge; issues record execution. Link instead of copying.

## Idea to delivery

1. **Idea:** open a Discussion explaining the user's problem, why it matters and how it fits our manifesto. No commitment yet.
2. **Triage:** classify as decline, defer, small change or significant proposal. Explain the rationale. Consider distraction, privacy, accessibility, cost and long-term maintenance.
3. **RFC:** for significant product or architecture changes, submit a numbered Markdown proposal using the RFC template. Compare alternatives, including doing nothing. Link the originating discussion.
4. **Decision:** maintainers record the outcome and rationale publicly. Accepted product behaviour becomes a versioned requirement via PR; significant architectural decisions become ADRs. Small changes may skip an RFC, but must still update affected requirements.
5. **Plan:** open actionable implementation issues linked to requirement IDs, specifications and any ADRs. Set acceptance criteria, scope, dependencies and milestone. Split large work into independently testable pieces.
6. **Implement:** branch and PR; reference the issue and requirement IDs. Add tests and evidence. Review before merge.
7. **Verify:** check acceptance criteria. Distinguish simulator tests from physical hardware tests. Update requirement status only with evidence. Close issues when their scope is complete; release only when milestone gates pass.

## Requirements and traceability
Use stable IDs such as TEL-001. Status: Proposed, Accepted, Implemented, Verified, Deferred, Rejected. Priority: MUST, SHOULD, MAY. IDs are never recycled. Accepted requirements change through reviewed PRs, not through comments or silent implementation changes. A requirement can have multiple issues and tests. One issue may reference several requirements.

Example (illustrative, not an existing issue): Discussion on outgoing calls -> TEL-001 -> ADR on modem interface -> implementation issue -> PR -> mock-modem test -> hardware evidence. A mock test does not verify real emergency calling.

## Work tracking
Suggested labels: idea, enhancement, bug, documentation, research, security, blocked, good first issue. Suggested board: Backlog, Ready, In progress, Review, Verification, Done. Milestones represent release goals, not calendar promises. A Ready issue has scope, acceptance criteria and known dependencies; Done means reviewed and verified for its declared scope. Report blockers in the issue.

## AI-assisted development
Agents read AGENTS.md and the relevant requirement and ADR before planning. Research upstream behaviour and cite source revisions. Produce a plan, interface, tests, implementation and independent review. Do not silently invent requirements, weaken tests, introduce Android dependencies or claim hardware verification from simulation. Humans approve scope and significant decisions.

## Governance
Prefer consensus and recorded rationale; maintainers decide when consensus cannot be reached. This is an initial working process, not a formal legal governance charter. Keep it small: no RFC for typo fixes or routine maintenance. Review this guide through PRs as the community grows.
