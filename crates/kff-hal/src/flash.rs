//! STM32F405 internal Flash erase and word-programming driver.
//!
//! Because Yie Ar Firmware copies itself into SRAM1 and remaps `0x0000_0000` to SRAM1 at boot,
//! this module executes entirely from zero-wait-state RAM and can safely erase/program
//! Flash Sectors 0..=3 (`0x0800_0000..0x0800_FFFF`) during in-system `.upd` updates.
//!
//! WARNING: In-place erase/rewrite of Sectors 0..=3 is NOT power-fail atomic. Callers
//! MUST run `kff_core::upd::validate_upd()` on the full 64 KB RAM image beforehand.
//! Power loss mid-flash requires recovery via `BOOT0` USB DFU or SWD.

use kff_core::memory_map::{FLASH_BASE, UPD_SIZE};

use crate::gpio;
use crate::regs::{
    disable_irq, dsb, enable_irq, flash as f, modify_reg, read_primask, read_reg, write_reg,
};

#[inline]
unsafe fn wait_busy() {
    while (read_reg(f::SR) & f::SR_BSY) != 0 {}
}

#[inline]
unsafe fn unlock() {
    write_reg(f::KEYR, f::KEY1);
    write_reg(f::KEYR, f::KEY2);
}

#[inline]
unsafe fn lock() {
    modify_reg(f::CR, 0, f::CR_LOCK);
}

/// RAII guard that locks Flash and restores the prior `PRIMASK` interrupt state on exit.
struct FlashCriticalGuard {
    prev_primask: u32,
}

impl FlashCriticalGuard {
    #[inline]
    unsafe fn enter() -> Self {
        let prev_primask = read_primask();
        disable_irq();
        unlock();
        Self { prev_primask }
    }
}

impl Drop for FlashCriticalGuard {
    #[inline]
    fn drop(&mut self) {
        unsafe {
            lock();
            if (self.prev_primask & 1) == 0 {
                enable_irq();
            }
        }
    }
}

/// Erases a single STM32F405 Flash sector (`0..=11`) using x32 parallelism.
/// Returns `true` if `FLASH->SR` reports no hardware errors.
/// Caller must hold `unlock()` and mask interrupts if erasing code sectors.
#[inline(never)]
pub unsafe fn sector_erase_unlocked(sector: u8) -> bool {
    wait_busy();
    write_reg(f::SR, f::SR_ERR_MASK);
    modify_reg(
        f::CR,
        f::CR_PSIZE_MASK | f::CR_SNB_MASK | f::CR_MER | f::CR_PG,
        f::CR_PSIZE_X32 | f::CR_SER | (((sector as u32) << f::CR_SNB_POS) & f::CR_SNB_MASK),
    );
    modify_reg(f::CR, 0, f::CR_STRT);
    dsb();
    wait_busy();
    modify_reg(f::CR, f::CR_SER, 0);
    (read_reg(f::SR) & f::SR_ERR_MASK) == 0
}

/// Programs `len_bytes` (must be a multiple of 4) from `src` to Flash `dest_addr` using x32 writes.
/// Returns `true` if `FLASH->SR` reports no hardware errors.
#[inline(never)]
pub unsafe fn program_words_unlocked(dest_addr: u32, src: *const u8, len_bytes: usize) -> bool {
    wait_busy();
    write_reg(f::SR, f::SR_ERR_MASK);
    modify_reg(
        f::CR,
        f::CR_SER | f::CR_MER | f::CR_PSIZE_MASK,
        f::CR_PSIZE_X32 | f::CR_PG,
    );
    dsb();

    let mut off = 0usize;
    let mut ok = true;
    while off < len_bytes {
        let word = u32::from_le_bytes([
            core::ptr::read_volatile(src.add(off)),
            core::ptr::read_volatile(src.add(off + 1)),
            core::ptr::read_volatile(src.add(off + 2)),
            core::ptr::read_volatile(src.add(off + 3)),
        ]);
        core::ptr::write_volatile((dest_addr as usize + off) as *mut u32, word);
        dsb();
        wait_busy();
        if (read_reg(f::SR) & f::SR_ERR_MASK) != 0 {
            ok = false;
            break;
        }
        off += 4;
    }

    modify_reg(f::CR, f::CR_PG, 0);
    ok
}

/// Erases and programs Flash Sectors 0..=3 (`0x0800_0000..0x0800_FFFF`, 64 KB) from a
/// validated `.upd` image staged in SRAM (`dat_ptr`).
///
/// Preserves and restores the caller's `PRIMASK` interrupt state and Flash lock on every
/// return path; LED toggles once per 16 KB sector.
///
/// # Safety
/// - Must execute from remapped SRAM1 (never Flash).
/// - `dat_ptr` must point to a valid, verified 65,536-byte `.upd` image in RAM.
pub unsafe fn program_upd_sectors(dat_ptr: *const u8) -> bool {
    {
        let _guard = FlashCriticalGuard::enter();

        for sector in 0u8..4u8 {
            gpio::led_toggle();
            let offset = (sector as u32) * (16 * 1024);
            if !sector_erase_unlocked(sector) {
                return false;
            }
            if !program_words_unlocked(FLASH_BASE + offset, dat_ptr.add(offset as usize), 16 * 1024)
            {
                return false;
            }
        }
    }

    // Verify all 65,536 programmed bytes against the SRAM source buffer.
    let mut off = 0usize;
    while off < UPD_SIZE {
        let expected = core::ptr::read_volatile(dat_ptr.add(off));
        let actual = core::ptr::read_volatile((FLASH_BASE as usize + off) as *const u8);
        if expected != actual {
            return false;
        }
        off += 1;
    }

    true
}
