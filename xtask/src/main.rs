mod elf;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use kff_core::memory_map::{CCMRAM_SIZE, FIRMWARE_SIZE, LAUNCHER_SIZE, MIN_STACK_SIZE, UPD_SIZE};
use kff_core::upd::validate_upd;

const TARGET_TRIPLE: &str = "thumbv7em-none-eabihf";
const UPD_OUTPUT_NAME: &str = "YieArFirmware_v0.1.upd";
const PRG_OUTPUT_NAME: &str = "yiearfirmware_launcher.prg";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask must sit under workspace root")
        .to_path_buf()
}

fn target_dir(root: &Path) -> PathBuf {
    match env::var_os("CARGO_TARGET_DIR") {
        Some(val) if !val.is_empty() => {
            let p = PathBuf::from(val);
            if p.is_absolute() {
                p
            } else {
                root.join(p)
            }
        }
        _ => root.join("target"),
    }
}

fn run_checked(cmd: &mut Command, label: &str) -> Result<(), String> {
    let status = cmd
        .status()
        .map_err(|e| format!("Failed to spawn {label}: {e}"))?;
    if !status.success() {
        return Err(format!("{label} failed with status {status}"));
    }
    Ok(())
}

fn build_firmware(root: &Path) -> Result<PathBuf, String> {
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    run_checked(
        Command::new(cargo)
            .current_dir(root)
            .args([
                "build",
                "-p",
                "yiearfirmware",
                "--target",
                TARGET_TRIPLE,
                "--release",
            ]),
        "cargo build (firmware)",
    )?;
    Ok(target_dir(root)
        .join(TARGET_TRIPLE)
        .join("release")
        .join("yiearfirmware"))
}

fn build_launcher(root: &Path) -> Result<PathBuf, String> {
    run_checked(
        Command::new("make")
            .current_dir(root.join("launcher"))
            .arg("bin"),
        "make bin (launcher)",
    )?;
    Ok(root.join("launcher/build/yiearfirmware_launcher.bin"))
}

fn build_launcher_prg(root: &Path) -> Result<PathBuf, String> {
    run_checked(
        Command::new("make")
            .current_dir(root.join("launcher"))
            .arg("prg"),
        "make prg (launcher)",
    )?;
    Ok(root.join("launcher/build").join(PRG_OUTPUT_NAME))
}

fn print_size_report(fw: &elf::ExtractedFirmware, launcher_size: usize) {
    let fw_free = FIRMWARE_SIZE.saturating_sub(fw.used_bytes);
    let fw_pct = (fw.used_bytes as f64 / FIRMWARE_SIZE as f64) * 100.0;

    let mut ccm_sys_used = 0u32;
    let mut ccm_crt_used = 0u32;
    let mut sram1_dat_used = 0u32;
    let mut sram2_scratch_used = 0u32;

    println!("\n=== YieArFirmware Resource Budget ===");
    println!(
        "{:<18} {:>10} {:>10} {:>10}",
        "Section", "VMA", "Size (B)", "Kind"
    );
    for s in &fw.sections {
        if matches!(
            s.name.as_str(),
            ".isr_vector"
                | ".text"
                | ".rodata"
                | ".data"
                | ".bss"
                | ".ccm_crt"
                | ".sram1_dat"
                | ".sram2_scratch"
        ) {
            println!(
                "{:<18} 0x{:08X} {:>10} {:>10}",
                s.name,
                s.vma,
                s.size,
                if s.is_nobits { "NOLOAD" } else { "FLASH" }
            );
            match s.name.as_str() {
                ".data" | ".bss" => ccm_sys_used += s.size,
                ".ccm_crt" => ccm_crt_used += s.size,
                ".sram1_dat" => sram1_dat_used += s.size,
                ".sram2_scratch" => sram2_scratch_used += s.size,
                _ => {}
            }
        }
    }

    let ccm_sys_total = (CCMRAM_SIZE / 2) as u32;
    let stack_avail = ccm_sys_total.saturating_sub(ccm_sys_used);

    println!("----------------------------------------------------");
    println!(
        "FLASH_FW  (48 KB): {:>6} / {:>6} B ({:>5.1}%), headroom {:>6} B",
        fw.used_bytes, FIRMWARE_SIZE, fw_pct, fw_free
    );
    println!(
        "LAUNCHER  (16 KB): {:>6} / {:>6} B",
        launcher_size, LAUNCHER_SIZE
    );
    println!(
        "CCMRAM_SYS(32 KB): {:>6} / {:>6} B, stack available {:>6} B (min {} B)",
        ccm_sys_used, ccm_sys_total, stack_avail, MIN_STACK_SIZE
    );
    println!("CCMRAM_CRT(32 KB): {:>6} / 32768 B (non-DMA)", ccm_crt_used);
    println!("SRAM1_DAT (64 KB): {:>6} / 65536 B (DMA)", sram1_dat_used);
    println!(
        "SRAM2_SCR (16 KB): {:>6} / 16384 B (DMA)",
        sram2_scratch_used
    );
}

fn cmd_build_upd() -> Result<(), String> {
    let root = workspace_root();
    let elf_path = build_firmware(&root)?;
    let launcher_path = build_launcher(&root)?;

    let elf_bytes =
        fs::read(&elf_path).map_err(|e| format!("Failed reading {}: {e}", elf_path.display()))?;
    let fw = elf::parse_and_extract(&elf_bytes)?;

    let launcher_bytes = fs::read(&launcher_path)
        .map_err(|e| format!("Failed reading {}: {e}", launcher_path.display()))?;
    if launcher_bytes.len() != LAUNCHER_SIZE {
        return Err(format!(
            "Launcher binary must be exactly {LAUNCHER_SIZE} bytes, got {}",
            launcher_bytes.len()
        ));
    }

    let mut upd = Vec::with_capacity(UPD_SIZE);
    upd.extend_from_slice(&fw.padded_48k);
    upd.extend_from_slice(&launcher_bytes);

    // Gate: validate against both PAL and NTSC rules before writing output artifact.
    let info_pal = validate_upd(&upd, false)
        .map_err(|e| format!("UPD validation failed (PAL): {e:?}"))?;
    let _info_ntsc = validate_upd(&upd, true)
        .map_err(|e| format!("UPD validation failed (NTSC): {e:?}"))?;

    let out_dir = target_dir(&root);
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Failed creating {}: {e}", out_dir.display()))?;
    let fw_bin_path = out_dir.join("yiearfirmware_fw.bin");
    let upd_path = out_dir.join(UPD_OUTPUT_NAME);
    fs::write(&fw_bin_path, &fw.padded_48k)
        .map_err(|e| format!("Failed writing {}: {e}", fw_bin_path.display()))?;
    fs::write(&upd_path, &upd)
        .map_err(|e| format!("Failed writing {}: {e}", upd_path.display()))?;

    print_size_report(&fw, launcher_bytes.len());
    println!("\n=== UPD Verification Gate: PASS ===");
    println!("Output image    : {} ({} bytes)", upd_path.display(), upd.len());
    println!(
        "Compat marker   : \"{}\"",
        String::from_utf8_lossy(info_pal.name_bytes())
    );
    println!("ARM initial SP  : 0x{:08X}", info_pal.initial_sp);
    println!("ARM Reset_Handl : 0x{:08X}", info_pal.reset_handler);
    println!("C64 Reset Vec   : ${:04X}", info_pal.c64_reset_vector);
    Ok(())
}

fn cmd_build_prg() -> Result<(), String> {
    let root = workspace_root();
    let prg_src = build_launcher_prg(&root)?;
    let prg_bytes =
        fs::read(&prg_src).map_err(|e| format!("Failed reading {}: {e}", prg_src.display()))?;
    if prg_bytes.len() < 2 || prg_bytes[0] != 0x01 || prg_bytes[1] != 0x08 {
        return Err(format!(
            "Invalid PRG header in {} (expected $0801 load address)",
            prg_src.display()
        ));
    }

    let out_dir = target_dir(&root);
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Failed creating {}: {e}", out_dir.display()))?;
    let prg_out = out_dir.join(PRG_OUTPUT_NAME);
    fs::write(&prg_out, &prg_bytes)
        .map_err(|e| format!("Failed writing {}: {e}", prg_out.display()))?;

    println!(
        "Built launcher PRG: {} ({} bytes, load $0801)",
        prg_out.display(),
        prg_bytes.len()
    );
    Ok(())
}

fn cmd_size() -> Result<(), String> {
    let root = workspace_root();
    let elf_path = target_dir(&root)
        .join(TARGET_TRIPLE)
        .join("release")
        .join("yiearfirmware");
    let launcher_path = root.join("launcher/build/yiearfirmware_launcher.bin");

    let elf_bytes = fs::read(&elf_path).map_err(|_| {
        format!(
            "Firmware ELF not found at {}. Run `cargo xtask build-upd` first.",
            elf_path.display()
        )
    })?;
    let fw = elf::parse_and_extract(&elf_bytes)?;
    let launcher_len = fs::metadata(&launcher_path).map(|m| m.len() as usize).unwrap_or(0);
    print_size_report(&fw, launcher_len);
    Ok(())
}

fn main() -> ExitCode {
    let arg = env::args().nth(1);
    let result = match arg.as_deref() {
        Some("build-upd") => cmd_build_upd(),
        Some("build-prg") => cmd_build_prg(),
        Some("size") => cmd_size(),
        _ => Err("Usage: cargo xtask <build-upd|build-prg|size>".to_string()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}
