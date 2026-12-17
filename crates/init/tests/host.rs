use std::process::Command;

#[test]
fn ordinary_invocation_fails_silently() {
    let result = Command::new(env!("CARGO_BIN_EXE_littleos-init"))
        .output()
        .expect("run host executable");
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert!(result.stderr.is_empty());
}
