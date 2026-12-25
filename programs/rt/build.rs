fn main() {
    // Relinks every program when the layout changes.
    println!("cargo:rerun-if-changed=../program.ld");
}
