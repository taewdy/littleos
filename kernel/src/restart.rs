//! Restarting the machine through its firmware: the standard PSCI call
//! SYSTEM_RESET (Arm DEN 0022F, section 5.1.12), and when to make it. Only the
//! `first-light` build does this. It is there to show that the kernel ran, also if
//! the screen stays dark.

/// The instruction that reaches the firmware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conduit {
    Hypervisor,
    Secure,
}

/// Function number of SYSTEM_RESET. It takes no arguments and never returns.
pub const SYSTEM_RESET: u64 = 0x8400_0009;

/// From the greeting to the restart, in nanoseconds. There are two builds because
/// something else, such as a watchdog, can also restart a phone after the same time
/// every time. Only our own restart moves by the difference.
pub const LIGHT_TIME: u64 = if cfg!(feature = "first-light-40") {
    40_000_000_000
} else {
    20_000_000_000
};

/// What the device tree's `psci` node says. PSCI 0.1 has other function numbers,
/// so only the later versions count.
pub fn conduit(compatible: &[u8], method: &[u8]) -> Option<Conduit> {
    let known = |one: &[u8]| matches!(one, b"arm,psci-0.2" | b"arm,psci-1.0");
    match method {
        _ if !compatible.split(|&byte| byte == 0).any(known) => None,
        b"hvc\0" => Some(Conduit::Hypervisor),
        b"smc\0" => Some(Conduit::Secure),
        _ => None,
    }
}

/// True once, when the timer's interrupt comes at or after `due`. Another
/// interrupt proves nothing about the timer.
pub fn is_due(timer: bool, now: u64, due: Option<u64>) -> bool {
    timer && due.is_some_and(|due| now >= due)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_standard_calls_through_a_named_instruction() {
        let both = b"arm,psci-1.0\0arm,psci-0.2\0arm,psci\0";
        assert_eq!(conduit(both, b"hvc\0"), Some(Conduit::Hypervisor));
        assert_eq!(conduit(b"arm,psci-0.2\0", b"smc\0"), Some(Conduit::Secure));
        for (compatible, method) in [
            (&b"arm,psci\0"[..], &b"smc\0"[..]),
            (b"arm,psci-1.0x\0", b"smc\0"),
            (b"", b"smc\0"),
            (both, b""),
            (both, b"smc"),
            (both, b"svc\0"),
        ] {
            assert_eq!(conduit(compatible, method), None);
        }
    }

    #[test]
    fn only_the_timer_restarts_and_never_early() {
        assert!(!is_due(true, 19, Some(20)));
        assert!(is_due(true, 20, Some(20)) && is_due(true, 21, Some(20)));
        assert!(!is_due(false, 21, Some(20)));
        assert!(!is_due(true, u64::MAX, None));
    }
}
