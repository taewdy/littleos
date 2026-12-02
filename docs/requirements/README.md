# Requirements

Canonical accepted product behaviour lives here. Initial domain entries are proposed, not verified. See [workflow](../WORKFLOW.md).

Use stable IDs, status (Proposed / Accepted / Implemented / Verified / Deferred / Rejected), priority (MUST / SHOULD / MAY), target milestone, dependencies, rationale, acceptance criteria and verification. Never recycle IDs. Link issues, ADRs and tests. Change through PRs.

## Domains
Functional: [telephony](functional/telephony.md), [messaging](functional/messaging.md), [contacts](functional/contacts.md), [location](functional/location.md), [application](functional/application.md), [interface](functional/user-interface.md).
Non-functional: [security](non-functional/security.md), [privacy](non-functional/privacy.md), [performance](non-functional/performance.md), [battery](non-functional/battery.md), [reliability](non-functional/reliability.md).

## Template
```markdown
## DOMAIN-001 — Title
- Status: Proposed
- Priority: MUST
- Target: TBD
- Dependencies: TBD
### Requirement and rationale
### Acceptance criteria
### Verification
```
