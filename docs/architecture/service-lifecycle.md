# Service lifecycle (proposed)
Explicit startup dependencies, readiness, bounded restart/backoff, shutdown and health checks. Persist durable state where needed; reconnect and reconcile hardware events after restart. Calls must not depend on optional cloud services or UI availability. Test crash recovery and event ordering with mock hardware.
