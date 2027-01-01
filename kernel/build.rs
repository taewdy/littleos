use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=kernel.ld");
    println!(
        "cargo:rustc-link-arg-bin=littleos-kernel=-T{}/kernel.ld",
        env!("CARGO_MANIFEST_DIR")
    );
    // Position independent, with a table of the addresses to correct at start. Some
    // are in read-only data of the prebuilt `core`, which is still writable then.
    for flag in ["-pie", "--no-dynamic-linker", "-znotext", "-znorelro"] {
        println!("cargo:rustc-link-arg-bin=littleos-kernel={flag}");
    }
    // tools/build.py builds the EL0 programs first and says where they are.
    // Without it only the library and its host tests can be built.
    println!("cargo:rerun-if-env-changed=LITTLEOS_PROGRAMS");
    if let Ok(programs) = std::env::var("LITTLEOS_PROGRAMS") {
        assert!(Path::new(&programs).is_absolute());
        println!("cargo:rustc-env=LITTLEOS_PROGRAMS={programs}");
    }
}
