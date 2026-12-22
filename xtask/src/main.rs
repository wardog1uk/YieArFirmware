mod elf;
mod protocol_gen;
mod ui;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

use kff_core::mappers::kff_menu::{CBM80_HEADER_LEN, CBM80_HEADER_OFFSET, CBM80_SIGNATURE};
use kff_core::memory_map::{
    CCMRAM_CRT_SIZE, CCMRAM_SIZE, FIRMWARE_SIZE, LAUNCHER_SIZE, MIN_STACK_SIZE, SRAM1_DAT_SIZE,
    SRAM2_SIZE, UPD_SIZE,
};
use kff_core::protocol::FW_VERSION_SHORT;
use kff_core::upd::{validate_upd, UpdInfo};
use ui::{display_path, format_bytes, format_duration, format_num, BarTone, Style};

const TARGET_TRIPLE: &str = "thumbv7em-none-eabihf";
const FW_BIN_OUTPUT_NAME: &str = "yiearfirmware_fw.bin";
const PRG_OUTPUT_NAME: &str = "yiearfirmware_launcher.prg";

fn upd_output_name() -> String {
    format!("YieArFirmware_v{FW_VERSION_SHORT}.upd")
}

struct BuildArtifact {
    label: &'static str,
    path: String,
    size: usize,
    note: Option<&'static str>,
}

struct PackagedUpd {
    fw: elf::ExtractedFirmware,
    launcher_size: usize,
    info_pal: UpdInfo,
    fw_bin_path: PathBuf,
    upd_path: PathBuf,
}

struct PackagedPrg {
    prg_path: PathBuf,
    size: usize,
}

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

fn is_verbose(args: &[String]) -> bool {
    args.iter().any(|a| a == "-v" || a == "--verbose")
        || env::var("V").is_ok_and(|v| !v.is_empty() && v != "0")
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

fn build_firmware(root: &Path, ui: &Style, verbose: bool) -> Result<PathBuf, String> {
    let start = Instant::now();
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    ui.action(
        "CARGO",
        &format!("yiearfirmware {}", ui.dim(&format!("({TARGET_TRIPLE})"))),
    );

    let mut cmd = Command::new(cargo);
    cmd.current_dir(root).args([
        "build",
        "-p",
        "yiearfirmware",
        "--target",
        TARGET_TRIPLE,
        "--release",
    ]);
    if !verbose {
        cmd.arg("--quiet");
    }
    run_checked(&mut cmd, "cargo build (firmware)")?;

    let elf_path = target_dir(root)
        .join(TARGET_TRIPLE)
        .join("release")
        .join("yiearfirmware");
    ui.ok(&format!(
        "{} {}",
        display_path(root, &elf_path),
        ui.dim(&format!("({})", format_duration(start.elapsed()))),
    ));
    Ok(elf_path)
}

fn generate_protocol_header(root: &Path, ui: &Style, log_always: bool) -> Result<PathBuf, String> {
    let header_path = root.join("launcher/build/kff_protocol.h");
    let wrote = protocol_gen::write_if_changed(&header_path)?;
    if wrote || log_always {
        ui.action("GEN", &display_path(root, &header_path));
    }
    Ok(header_path)
}

fn run_launcher_make(root: &Path, target: &str, ui: &Style, verbose: bool) -> Result<(), String> {
    generate_protocol_header(root, ui, false)?;
    let mut cmd = Command::new("make");
    cmd.current_dir(root.join("launcher"));
    if !verbose {
        cmd.arg("--no-print-directory");
    }
    cmd.arg(format!("V={}", if verbose { 1 } else { 0 }))
        .arg("MSG_PREFIX=launcher/")
        .arg("PROTOCOL_H_READY=1")
        .arg(target);
    run_checked(&mut cmd, &format!("make {target} (launcher)"))
}

fn build_launcher_bin(root: &Path, ui: &Style, verbose: bool) -> Result<PathBuf, String> {
    let start = Instant::now();
    run_launcher_make(root, "bin", ui, verbose)?;
    let bin_path = root.join("launcher/build/yiearfirmware_launcher.bin");
    let size = fs::metadata(&bin_path).map(|m| m.len() as usize).unwrap_or(0);
    ui.ok(&format!(
        "{} {}",
        display_path(root, &bin_path),
        ui.dim(&format!(
            "({}, {})",
            format_bytes(size),
            format_duration(start.elapsed())
        )),
    ));
    Ok(bin_path)
}

fn build_launcher_prg(root: &Path, ui: &Style, verbose: bool) -> Result<PathBuf, String> {
    let start = Instant::now();
    run_launcher_make(root, "prg", ui, verbose)?;
    let prg_path = root.join("launcher/build").join(PRG_OUTPUT_NAME);
    let size = fs::metadata(&prg_path).map(|m| m.len() as usize).unwrap_or(0);
    ui.ok(&format!(
        "{} {}",
        display_path(root, &prg_path),
        ui.dim(&format!(
            "({}, {})",
            format_bytes(size),
            format_duration(start.elapsed())
        )),
    ));
    Ok(prg_path)
}

fn build_launcher_all(root: &Path, ui: &Style, verbose: bool) -> Result<(PathBuf, PathBuf), String> {
    let start = Instant::now();
    run_launcher_make(root, "all", ui, verbose)?;
    let bin_path = root.join("launcher/build/yiearfirmware_launcher.bin");
    let prg_path = root.join("launcher/build").join(PRG_OUTPUT_NAME);
    let bin_size = fs::metadata(&bin_path).map(|m| m.len() as usize).unwrap_or(0);
    let prg_size = fs::metadata(&prg_path).map(|m| m.len() as usize).unwrap_or(0);
    let elapsed = format_duration(start.elapsed());
    ui.ok(&format!(
        "{} {}",
        display_path(root, &bin_path),
        ui.dim(&format!("({}, {elapsed})", format_bytes(bin_size))),
    ));
    ui.ok(&format!(
        "{} {}",
        display_path(root, &prg_path),
        ui.dim(&format!("({}, {elapsed})", format_bytes(prg_size))),
    ));
    Ok((bin_path, prg_path))
}

fn package_upd(
    root: &Path,
    elf_path: &Path,
    launcher_path: &Path,
    ui: &Style,
) -> Result<PackagedUpd, String> {
    let elf_bytes =
        fs::read(elf_path).map_err(|e| format!("Failed reading {}: {e}", elf_path.display()))?;
    let fw = elf::parse_and_extract(&elf_bytes)?;

    let launcher_bytes = fs::read(launcher_path)
        .map_err(|e| format!("Failed reading {}: {e}", launcher_path.display()))?;
    if launcher_bytes.len() != LAUNCHER_SIZE {
        return Err(format!(
            "Launcher binary must be exactly {LAUNCHER_SIZE} bytes, got {}",
            launcher_bytes.len()
        ));
    }

    // Verify YieArFirmware's virtual CBM80 header at 0x0014..0x001C (remapped to $8000..$8008
    // by KffMenuState so C64-side resets in 16K mode cleanly re-enter the Launcher).
    let hdr = &launcher_bytes[CBM80_HEADER_OFFSET..CBM80_HEADER_OFFSET + CBM80_HEADER_LEN];
    if hdr[4..9] != CBM80_SIGNATURE {
        return Err(format!(
            "Launcher missing virtual CBM80 signature at 0x{:04X}: got {:02X?}",
            CBM80_HEADER_OFFSET + 4,
            &hdr[4..9]
        ));
    }
    let cold_vec = u16::from_le_bytes([hdr[0], hdr[1]]);
    let warm_vec = u16::from_le_bytes([hdr[2], hdr[3]]);
    if !(0x801D..=0xB7FF).contains(&cold_vec) || !(0x801D..=0xB7FF).contains(&warm_vec) {
        return Err(format!(
            "Launcher virtual CBM80 vectors out of 16K ROM range: cold=${cold_vec:04X}, warm=${warm_vec:04X}"
        ));
    }

    let mut upd = Vec::with_capacity(UPD_SIZE);
    upd.extend_from_slice(&fw.padded_48k);
    upd.extend_from_slice(&launcher_bytes);

    // Gate: validate against both PAL and NTSC rules before writing output artifacts.
    let info_pal = validate_upd(upd.as_slice(), false)
        .map_err(|e| format!("UPD validation failed (PAL): {e:?}"))?;
    let _info_ntsc = validate_upd(upd.as_slice(), true)
        .map_err(|e| format!("UPD validation failed (NTSC): {e:?}"))?;
    ui.action(
        "VERIFY",
        &format!(
            "PAL & NTSC checks passed {}",
            ui.dim(&format!(
                "(\"{}\")",
                String::from_utf8_lossy(info_pal.name_bytes())
            ))
        ),
    );

    let out_dir = target_dir(root);
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Failed creating {}: {e}", out_dir.display()))?;
    let fw_bin_path = out_dir.join(FW_BIN_OUTPUT_NAME);
    let upd_path = out_dir.join(upd_output_name());
    fs::write(&fw_bin_path, &fw.padded_48k)
        .map_err(|e| format!("Failed writing {}: {e}", fw_bin_path.display()))?;
    fs::write(&upd_path, &upd)
        .map_err(|e| format!("Failed writing {}: {e}", upd_path.display()))?;

    ui.action(
        "PACK",
        &format!(
            "{} {}",
            display_path(root, &fw_bin_path),
            ui.dim(&format!("({})", format_bytes(fw.padded_48k.len()))),
        ),
    );
    ui.action(
        "PACK",
        &format!(
            "{} {}",
            display_path(root, &upd_path),
            ui.dim(&format!("({})", format_bytes(upd.len()))),
        ),
    );

    Ok(PackagedUpd {
        fw,
        launcher_size: launcher_bytes.len(),
        info_pal,
        fw_bin_path,
        upd_path,
    })
}

fn stage_prg(root: &Path, prg_src: &Path, ui: &Style) -> Result<PackagedPrg, String> {
    let prg_bytes =
        fs::read(prg_src).map_err(|e| format!("Failed reading {}: {e}", prg_src.display()))?;
    if prg_bytes.len() < 2 || prg_bytes[0] != 0x01 || prg_bytes[1] != 0x08 {
        return Err(format!(
            "Invalid PRG header in {} (expected $0801 load address)",
            prg_src.display()
        ));
    }

    let out_dir = target_dir(root);
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Failed creating {}: {e}", out_dir.display()))?;
    let prg_out = out_dir.join(PRG_OUTPUT_NAME);
    fs::write(&prg_out, &prg_bytes)
        .map_err(|e| format!("Failed writing {}: {e}", prg_out.display()))?;

    ui.action(
        "STAGE",
        &format!(
            "{} {}",
            display_path(root, &prg_out),
            ui.dim(&format!("({}, load $0801)", format_bytes(prg_bytes.len()))),
        ),
    );

    Ok(PackagedPrg {
        prg_path: prg_out,
        size: prg_bytes.len(),
    })
}

fn print_size_report(fw: &elf::ExtractedFirmware, launcher_size: usize, ui: &Style) {
    let fw_free = FIRMWARE_SIZE.saturating_sub(fw.used_bytes);

    let mut ccm_sys_used = 0usize;
    let mut ccm_crt_used = 0usize;
    let mut sram1_dat_used = 0usize;
    let mut sram2_scratch_used = 0usize;

    ui.section("Sections");
    println!(
        "  {} {} {} {}",
        ui.dim(&format!("{:<16}", "Section")),
        ui.dim(&format!("{:<10}", "VMA")),
        ui.dim(&format!("{:>10}", "Size")),
        ui.dim(&format!("{:>8}", "Region")),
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
            let size_col = format!("{:>10}", format_bytes(s.size as usize));
            let kind_raw = if s.is_nobits { "NOLOAD" } else { "FLASH" };
            let kind_padded = format!("{kind_raw:>8}");
            let kind_col = if s.is_nobits {
                ui.dim(&kind_padded)
            } else {
                ui.cyan(&kind_padded)
            };
            println!(
                "  {:<16} 0x{:08X} {} {}",
                s.name, s.vma, size_col, kind_col
            );
            match s.name.as_str() {
                ".data" | ".bss" => ccm_sys_used += s.size as usize,
                ".ccm_crt" => ccm_crt_used += s.size as usize,
                ".sram1_dat" => sram1_dat_used += s.size as usize,
                ".sram2_scratch" => sram2_scratch_used += s.size as usize,
                _ => {}
            }
        }
    }

    let ccm_sys_total = CCMRAM_SIZE - CCMRAM_CRT_SIZE;
    let stack_avail = ccm_sys_total.saturating_sub(ccm_sys_used);

    ui.section("Memory Budget");
    ui.budget_row(
        "FLASH_FW",
        "48 KB",
        fw.used_bytes,
        FIRMWARE_SIZE,
        BarTone::Usage,
        &format!("({} B free)", format_num(fw_free as u64)),
    );
    let (launcher_tone, launcher_note) = if launcher_size == 0 {
        (BarTone::Missing, "(not built)")
    } else {
        (BarTone::Fixed, "(ROM image)")
    };
    ui.budget_row(
        "LAUNCHER",
        "16 KB",
        launcher_size,
        LAUNCHER_SIZE,
        launcher_tone,
        launcher_note,
    );
    ui.budget_row(
        "CCMRAM_SYS",
        "32 KB",
        ccm_sys_used,
        ccm_sys_total,
        BarTone::Stack {
            avail: stack_avail,
            min_required: MIN_STACK_SIZE,
        },
        &format!(
            "({} B stack, min {} B)",
            format_num(stack_avail as u64),
            format_num(MIN_STACK_SIZE as u64),
        ),
    );
    ui.budget_row(
        "CCMRAM_CRT",
        "32 KB",
        ccm_crt_used,
        CCMRAM_CRT_SIZE,
        BarTone::Fixed,
        "(non-DMA)",
    );
    ui.budget_row(
        "SRAM1_DAT",
        "64 KB",
        sram1_dat_used,
        SRAM1_DAT_SIZE,
        BarTone::Fixed,
        "(DMA)",
    );
    ui.budget_row(
        "SRAM2_SCR",
        "16 KB",
        sram2_scratch_used,
        SRAM2_SIZE,
        BarTone::Fixed,
        "(DMA)",
    );
}

fn print_verification(info: &UpdInfo, ui: &Style) {
    ui.section("UPD Verification");
    ui.kv("Status", &format!("{} {}", ui.green("PASS"), ui.dim("(PAL & NTSC)")));
    ui.kv(
        "Compat marker",
        &format!("\"{}\"", String::from_utf8_lossy(info.name_bytes())),
    );
    ui.kv("ARM Initial SP", &format!("0x{:08X}", info.initial_sp));
    ui.kv("ARM Reset_Handler", &format!("0x{:08X}", info.reset_handler));
    ui.kv("C64 Reset Vector", &format!("${:04X}", info.c64_reset_vector));
}

fn print_artifacts(artifacts: &[BuildArtifact], ui: &Style) {
    ui.section("Artifacts");
    let max_path = artifacts.iter().map(|a| a.path.len()).max().unwrap_or(0);
    for art in artifacts {
        let label_col = format!("{:<18}", art.label);
        let path_col = format!("{:<width$}", art.path, width = max_path);
        let size_col = format!("{:>10}", format_bytes(art.size));
        match art.note {
            Some(note) => println!(
                "  {} {}  {}  {}",
                ui.dim(&label_col),
                path_col,
                ui.bold(&size_col),
                ui.dim(note),
            ),
            None => println!(
                "  {} {}  {}",
                ui.dim(&label_col),
                path_col,
                ui.bold(&size_col),
            ),
        }
    }
}

fn cmd_build_all(ui: &Style, verbose: bool) -> Result<(), String> {
    let total_start = Instant::now();
    let root = workspace_root();
    ui.banner("Build All");

    ui.step(1, 3, "Firmware (STM32F405, release)");
    let elf_path = build_firmware(&root, ui, verbose)?;

    ui.step(2, 3, "Launcher (C64 ROM + PRG)");
    let (launcher_bin, launcher_prg) = build_launcher_all(&root, ui, verbose)?;

    ui.step(3, 3, "Package & Verify");
    let upd = package_upd(&root, &elf_path, &launcher_bin, ui)?;
    let prg = stage_prg(&root, &launcher_prg, ui)?;

    print_size_report(&upd.fw, upd.launcher_size, ui);
    print_verification(&upd.info_pal, ui);
    print_artifacts(
        &[
            BuildArtifact {
                label: "Firmware binary",
                path: display_path(&root, &upd.fw_bin_path),
                size: FIRMWARE_SIZE,
                note: None,
            },
            BuildArtifact {
                label: "UPD flash image",
                path: display_path(&root, &upd.upd_path),
                size: UPD_SIZE,
                note: None,
            },
            BuildArtifact {
                label: "Launcher PRG",
                path: display_path(&root, &prg.prg_path),
                size: prg.size,
                note: Some("(load $0801, mock STM32)"),
            },
        ],
        ui,
    );

    ui.finish_ok(&format!(
        "Build succeeded in {}",
        format_duration(total_start.elapsed())
    ));
    Ok(())
}

fn cmd_build_upd(ui: &Style, verbose: bool) -> Result<(), String> {
    let total_start = Instant::now();
    let root = workspace_root();
    ui.banner("Build UPD");

    ui.step(1, 3, "Firmware (STM32F405, release)");
    let elf_path = build_firmware(&root, ui, verbose)?;

    ui.step(2, 3, "Launcher (C64 16 KB ROM)");
    let launcher_bin = build_launcher_bin(&root, ui, verbose)?;

    ui.step(3, 3, "Package & Verify");
    let upd = package_upd(&root, &elf_path, &launcher_bin, ui)?;

    print_size_report(&upd.fw, upd.launcher_size, ui);
    print_verification(&upd.info_pal, ui);
    print_artifacts(
        &[
            BuildArtifact {
                label: "Firmware binary",
                path: display_path(&root, &upd.fw_bin_path),
                size: FIRMWARE_SIZE,
                note: None,
            },
            BuildArtifact {
                label: "UPD flash image",
                path: display_path(&root, &upd.upd_path),
                size: UPD_SIZE,
                note: None,
            },
        ],
        ui,
    );

    ui.finish_ok(&format!(
        "Build succeeded in {}",
        format_duration(total_start.elapsed())
    ));
    Ok(())
}

fn cmd_build_prg(ui: &Style, verbose: bool) -> Result<(), String> {
    let total_start = Instant::now();
    let root = workspace_root();
    ui.banner("Build PRG");

    ui.step(1, 2, "Launcher (C64 standalone PRG)");
    let launcher_prg = build_launcher_prg(&root, ui, verbose)?;

    ui.step(2, 2, "Stage & Verify");
    let prg = stage_prg(&root, &launcher_prg, ui)?;

    print_artifacts(
        &[BuildArtifact {
            label: "Launcher PRG",
            path: display_path(&root, &prg.prg_path),
            size: prg.size,
            note: Some("(load $0801, mock STM32)"),
        }],
        ui,
    );

    ui.finish_ok(&format!(
        "Build succeeded in {}",
        format_duration(total_start.elapsed())
    ));
    Ok(())
}

fn cmd_size(ui: &Style) -> Result<(), String> {
    let root = workspace_root();
    let elf_path = target_dir(&root)
        .join(TARGET_TRIPLE)
        .join("release")
        .join("yiearfirmware");
    let launcher_path = root.join("launcher/build/yiearfirmware_launcher.bin");

    let elf_bytes = fs::read(&elf_path).map_err(|_| {
        format!(
            "Firmware ELF not found at {}. Run `make upd` or `cargo xtask build-upd` first.",
            display_path(&root, &elf_path)
        )
    })?;
    let fw = elf::parse_and_extract(&elf_bytes)?;
    let launcher_len = fs::metadata(&launcher_path)
        .map(|m| m.len() as usize)
        .unwrap_or(0);

    ui.banner("Resource Budget");
    print_size_report(&fw, launcher_len, ui);
    Ok(())
}

fn cmd_gen_protocol(ui: &Style, quiet: bool) -> Result<(), String> {
    let root = workspace_root();
    if quiet {
        let header_path = root.join("launcher/build/kff_protocol.h");
        protocol_gen::write_if_changed(&header_path)?;
    } else {
        generate_protocol_header(&root, ui, true)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let verbose = is_verbose(&args);
    let quiet = args.iter().any(|a| a == "-q" || a == "--quiet");
    let subcmd = args.iter().find(|a| !a.starts_with('-')).map(String::as_str);

    let ui = Style::detect_stdout();
    let result = match subcmd {
        Some("build-all") => cmd_build_all(&ui, verbose),
        Some("build-upd") => cmd_build_upd(&ui, verbose),
        Some("build-prg") => cmd_build_prg(&ui, verbose),
        Some("gen-protocol") => cmd_gen_protocol(&ui, quiet),
        Some("size") => cmd_size(&ui),
        _ => Err(
            "Usage: cargo xtask <build-all|build-upd|build-prg|gen-protocol|size> [--verbose]"
                .to_string(),
        ),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            Style::detect_stderr().error(&msg);
            ExitCode::FAILURE
        }
    }
}
