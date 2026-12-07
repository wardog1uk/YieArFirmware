use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace_root = manifest_dir.parent().unwrap();
    let target_dir = match env::var_os("CARGO_TARGET_DIR") {
        Some(val) if !val.is_empty() => {
            let p = PathBuf::from(val);
            if p.is_absolute() {
                p
            } else {
                workspace_root.join(p)
            }
        }
        _ => workspace_root.join("target"),
    };
    let _ = fs::create_dir_all(&target_dir);
    let map_path = target_dir.join("yiearfirmware.map");

    println!("cargo:rerun-if-changed=memory.x");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_TARGET_DIR");
    println!("cargo:rustc-link-search={}", manifest_dir.display());
    println!("cargo:rustc-link-arg-bin=yiearfirmware=-Tmemory.x");
    println!("cargo:rustc-link-arg-bin=yiearfirmware=--nmagic");
    println!("cargo:rustc-link-arg-bin=yiearfirmware=--gc-sections");
    println!(
        "cargo:rustc-link-arg-bin=yiearfirmware=-Map={}",
        map_path.display()
    );
}
