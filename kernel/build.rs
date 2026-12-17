fn main() {
    println!("cargo:rerun-if-changed=kernel.ld");
    println!(
        "cargo:rustc-link-arg-bin=littleos-kernel=-T{}/kernel.ld",
        env!("CARGO_MANIFEST_DIR")
    );
}
