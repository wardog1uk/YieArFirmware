use std::env;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace_root = manifest_dir.parent().unwrap();
    let map_path = workspace_root.join("target").join("yiearfirmware.map");

    println!("cargo:rerun-if-changed=memory.x");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-link-search={}", manifest_dir.display());
    println!("cargo:rustc-link-arg-bin=yiearfirmware=-Tmemory.x");
    println!("cargo:rustc-link-arg-bin=yiearfirmware=--nmagic");
    println!("cargo:rustc-link-arg-bin=yiearfirmware=--gc-sections");
    println!(
        "cargo:rustc-link-arg-bin=yiearfirmware=-Map={}",
        map_path.display()
    );
}
