// The rule files are embedded with include_dir; rebuild when a file is added or changed.
fn main() {
    println!("cargo:rerun-if-changed=../../regelwerk");
}
