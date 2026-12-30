# Service lifecycle (proposed)
Explicit startup dependencies, readiness, bounded restart/backoff, shutdown and health checks. Persist durable state where needed; reconnect and reconcile hardware events after restart. Calls must not depend on optional cloud services or UI availability. Test crash recovery and event ordering with mock hardware.

## Pause before a restart (TEL-001, REL-001)

`init` restarts a service that ended, for as long as the phone runs. The first pause is 0.1 s. Each further one is twice as long, up to a limit per service, and a life of 60 s starts again at 0.1 s. A call dialled while `phone` is down waits for it, so the limit is part of how long an emergency call can be held up.

| Service | Longest pause | Why | CPU use if it crashes at every start | If it loops at every start |
| --- | --- | --- | --- | --- |
| `phone` | 2 s | Every call needs it | 2% | 50% |
| `ui` | 2 s | Dialling and ending a call need it | 13% | 60% |
| `data` | 5 s | Calls work without it. While it is down `phone` gets an error at once, while a hanging one makes `phone` wait. Texts that arrive meanwhile are delivered again by the network | 8% | 50% |
| `location` | 30 s | No call or text needs it | below 1% | 6% |

- **CPU use** is the share of one core in the long run, only while that service fails every time. A crash is counted with the longest slow turn measured for it: `ui` 0.28 s, `data` 0.42 s, `phone` 0.02 s, `location` 0.013 s, plus 0.03 s to load it. A loop is counted with the CPU time after which the kernel ends it: 2 s, `ui` 3 s, `data` 5 s. These are estimates from QEMU, to be measured on a handset.
- **Healthy services are not starved.** Programs take turns of 10 ms, so one that loops delays the others but does not stop them. Between restarts `init` sleeps, and a healthy phone does not wake for this.
- **The price is battery.** A `phone` or `ui` that loops at every start keeps a core about half busy until it is repaired. That is chosen on purpose: the alternative is a longer wait for a call.
- A hang must first be noticed. The wait for a call is therefore the time limit of the hanging service plus the pause: up to about 4 s for `phone`, 5 s for `ui`.
