# YieArFirmware

> [!CAUTION]
>
> ## ⚠️ ALPHA SOFTWARE — TRY AT YOUR OWN RISK ⚠️
>
> **YieArFirmware is early, experimental ALPHA software.** It is incomplete, under active development, and **not** ready for everyday use.
>
> - **DO NOT build or flash this firmware onto a Kung Fu Flash cartridge unless you have the ability to reflash the official Kung Fu Flash firmware** (via STM32 USB DFU with the `BOOT0` jumper or an ST-Link SWD programmer) if something goes wrong.
> - **In-place `.upd` flashing overwrites internal Flash without a separate immutable bootloader.** A bug, crash, or power loss during flashing can leave the cartridge unable to boot from internal Flash until recovered over USB DFU or SWD.
> - **USE STRICTLY AT YOUR OWN RISK.** This software is provided as-is, with no warranty of any kind. The authors and contributors are not responsible for bricked cartridges, hardware damage, or data loss.

---

## Overview

**YieArFirmware** is a ground-up replacement firmware for the [Kung Fu Flash](https://codeberg.org/KimJorgensen/KungFuFlash) (Rev 1 / Rev 2, `STM32F405RGT6`) Commodore 64/128 cartridge.

- **MCU Firmware**: Written in zero-dependency `no_std` Rust (`thumbv7em-none-eabihf`).
- **C64 Launcher ROM**: 16 KB launcher written in C and 6502 assembly (`cc65` / `ca65` / `ld65`).
- **Update Compatibility**: Builds 65,536-byte `.upd` images compatible with the Kung Fu Flash `.upd` format (as well as USB DFU / SWD flashing at `0x08000000`).

## Current Status

YieArFirmware is currently at an early alpha milestone:

- **Implemented**: STM32 boot/SRAM remap, C64 bus interface & PAL/NTSC `PHI2` timing, 4-bit SDIO MicroSD driver, read-only FAT16/FAT32 (with LFN) file browser, and bidirectional `.upd` flashing (including returning to stock Kung Fu Flash).
- **Not yet implemented**: PRG/P00/TXT loading, CRT mappers, EasyFlash EAPI, freezers, D64/D71/D81/T64 disk & tape emulation, persistent settings, and USB CDC / EF3USB support.

## Project Structure

- `crates/kff-core` — Platform-independent `no_std` logic (memory map, `.upd` validation, FAT16/FAT32, PETSCII, bus protocol).
- `crates/kff-hal` — Bare-metal STM32F405 hardware drivers (clocks, GPIO, C64 bus timer/ISR, SDIO, internal Flash).
- `firmware` — STM32F405 firmware binary entrypoint and linker script.
- `launcher` — 16 KB C64 launcher ROM (C + 6502 assembly).
- `xtask` — Build and verification tooling for producing and validating `.upd` images.

## Building & Testing

**Prerequisites**: Rust toolchain (pinned in `rust-toolchain.toml`, including the `thumbv7em-none-eabihf` target), `make`, and `cc65` (`cc65`, `ca65`, `ld65`).

From the repository root, use `make` to build, test, or clean the whole project (Rust firmware, `xtask`, and C64 launcher):

```bash
# Build everything (64 KB .upd firmware image and standalone launcher .prg)
make

# Run host unit tests
make test

# Show Flash/RAM size budget report
make size

# Clean all Rust (target/) and launcher (launcher/build/) build artifacts
make clean

# List all available Make targets (upd, prg, launcher, etc.)
make help
```

Pass `V=1` to any `make` target to show full compiler, linker, and Cargo commands (or `NO_COLOR=1` to disable colored output). You can also invoke Cargo directly (`cargo test`, `cargo xtask build-all`, `cargo xtask build-upd`, `cargo xtask build-prg`, `cargo xtask size`).

### Testing the Launcher (`.prg`)

The standalone PRG build (`make prg` or `make`, producing `target/yiearfirmware_launcher.prg`) links the unmodified launcher UI (`launcher/src/main.c`) against a built-in mock STM32 and virtual SD backend (`launcher/src/mock_stm32.c`), while the 16 KB cartridge ROM (`yiearfirmware_launcher.bin` inside `.upd`) continues to use real `$DE00..$DE09` hardware I/O.

Load and run `target/yiearfirmware_launcher.prg` in a C64 emulator (e.g. VICE `x64sc target/yiearfirmware_launcher.prg`) or on a C64 without a Kung Fu Flash cartridge to interactively test:

- **Paged file browser & navigation**: Multi-page root directory (`<`/`>`), subdirectories (`/FIRMWARE/`, `/GAMES/`, `/GAMES/CLASSIC/`, `/DEMOS/`, `/EMPTY/`), `..` / `DEL` parent navigation, and all file badges (`DIR`, `UPD`, `PRG`, `CRT`, `D64`, `T64`, `P00`, `TXT`).
- **Firmware update dialogs**: Valid `.UPD` confirmation (`[Y]`/`[N]`) and simulated flashing + reboot, PAL-only `.UPD` blocking on NTSC, and error banners for corrupt/invalid `.UPD` files.
- **Hardware diagnostics (`[I]`)**: Auto-detected PAL/NTSC video standard, simulated `PHI2` period, interactive `[SPACE]` ping/echo verification, `[B]` back, and `[R]` soft reboot.

> [!WARNING]
> Again: **do not flash the resulting `.upd` file** unless you are prepared to recover your cartridge using STM32 USB DFU (`BOOT0` jumper) or SWD (ST-Link) with an official Kung Fu Flash firmware image.

## License

This project is licensed under the GNU General Public License v3.0 — see the [LICENSE](LICENSE) file for details.
