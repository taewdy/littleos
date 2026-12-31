# Agent instructions
Read README, docs/WORKFLOW.md, relevant requirements and ADRs before work. Preserve independent Rust-first direction and manifesto. Link changes to issue and requirement IDs; distinguish proposals from accepted requirements. Research upstream at pinned revisions and document provenance. Plan, write tests, implement, review and report exact verification commands/results. Never weaken criteria to pass tests or claim hardware results from mocks. Prefer safe Rust, documented unsafe, least privilege and no unnecessary dependencies. No secrets or personal location data in logs/tests. Update docs with behavioural changes. Raise blockers and scope conflicts for human review.

## Tests that can run away

Mutation, fuzz and other tests of deliberately broken code can allocate without end. On 2026-12-31 one test program reached 84 GB on a 32 GB Mac; an earlier run ended in a kernel panic. Run them only through a runner that:

- starts each run in its own process group and kills the whole group on every way out. Killing `cargo` alone leaves the test program running;
- checks memory several times a second and kills the run if any process passes 2 GB. A timeout alone is too slow;
- runs one mutant at a time.
