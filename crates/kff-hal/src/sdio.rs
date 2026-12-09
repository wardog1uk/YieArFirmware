//! 4-bit STM32F405 SDIO MicroSD driver implementing `kff_core::fat::BlockDevice`.
//!
//! Pinned to `firmware/stm32f4xx/diskio.c` @ `c531db3779295cda2582294aabb6c3ff654b1e48`:
//! - Pins: `PC8..PC11` (`D0..D3`), `PC12` (`CK`), `PD2` (`CMD`), AF12, high speed, pull-ups
//! - Clocks at 400 kHz during card init, then switches to 4-bit wide bus at **12 MHz**
//!   (`CLKDIV = 2`, 48 MHz / 4) to prevent `RXOVERR` FIFO overruns while the priority-0
//!   `TIM1_CC` C64 bus interrupt is active.

use kff_core::fat::{BlockDevice, FatError};

use crate::clock::{delay_us, timer_elapsed, timer_start_ms};
use crate::gpio;
use crate::regs::{dsb, gpio as g, modify_reg, rcc, read_reg, sdio as s, write_reg};

const CT_MMC: u8 = 0x01;
const CT_SD1: u8 = 0x02;
const CT_SD2: u8 = 0x04;
const CT_SDC: u8 = CT_SD1 | CT_SD2;
const CT_BLOCK: u8 = 0x08;

const BIT30: u32 = 1 << 30;
const BIT31: u32 = 1 << 31;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RespType {
    None,
    Short,
    Long,
}

/// STM32F405 SDIO card controller state.
pub struct SdioCard {
    rca: u32,
    card_type: u8,
    initialized: bool,
    last_sta: u32,
}

impl SdioCard {
    pub const fn new() -> Self {
        Self {
            rca: 0,
            card_type: 0,
            initialized: false,
            last_sta: 0,
        }
    }

    pub fn last_sta(&self) -> u32 {
        self.last_sta
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    fn hw_init() {
        unsafe {
            // Pull-up on PC8..PC11 (D0..D3) & PD2 (CMD); none on PC12 (CK)
            modify_reg(
                g::GPIOC_BASE + g::PUPDR,
                0x03FF_0000, // PC8..PC12
                0x0055_0000, // Pull-up on PC8..PC11
            );
            modify_reg(g::GPIOD_BASE + g::PUPDR, 0b11 << 4, 0b01 << 4);

            // High speed on PC8..PC12 and PD2
            modify_reg(g::GPIOC_BASE + g::OSPEEDR, 0x03FF_0000, 0x02AA_0000);
            modify_reg(g::GPIOD_BASE + g::OSPEEDR, 0b11 << 4, 0b10 << 4);

            // AF12 (SDIO) on PC8..PC12 (AFRH[19:0]) and PD2 (AFRL[11:8])
            modify_reg(g::GPIOC_BASE + g::AFRH, 0x000F_FFFF, 0x000C_CCCC);
            modify_reg(g::GPIOC_BASE + g::MODER, 0x03FF_0000, 0x02AA_0000);

            modify_reg(g::GPIOD_BASE + g::AFRL, 0xF << 8, 0xC << 8);
            modify_reg(g::GPIOD_BASE + g::MODER, 0b11 << 4, 0b10 << 4);

            // Enable and pulse-reset SDIO peripheral (read-back per Errata 2.1.13)
            modify_reg(rcc::APB2ENR, 0, rcc::APB2ENR_SDIOEN);
            let _ = read_reg(rcc::APB2ENR);
            dsb();
            modify_reg(rcc::APB2RSTR, 0, rcc::APB2RSTR_SDIORST);
            modify_reg(rcc::APB2RSTR, rcc::APB2RSTR_SDIORST, 0);

            write_reg(s::POWER, s::POWER_ON);
            // RM0090: wait >= 3 SDIOCLK + 2 PCLK2 after POWER write
            delay_us(10);

            // 400 kHz init clock: 48_000 kHz / (118 + 2) = 400 kHz
            write_reg(s::CLKCR, s::CLKCR_CLKEN | ((48_000 / 400) - 2));
            delay_us(200); // >= 80 SD clock cycles at 400 kHz

            write_reg(s::DTIMER, 24_000_000);
        }
    }

    pub fn deinit(&mut self) {
        self.initialized = false;
        self.rca = 0;
        self.card_type = 0;
        unsafe {
            modify_reg(s::CLKCR, s::CLKCR_CLKEN, 0);
            while (read_reg(s::STA) & s::STA_CMDACT) != 0 {}
            write_reg(s::POWER, 0);
            delay_us(10);
            modify_reg(rcc::APB2ENR, rcc::APB2ENR_SDIOEN, 0);
            dsb();

            // Return SDIO pins to floating inputs
            modify_reg(g::GPIOC_BASE + g::MODER, 0x03FF_0000, 0);
            modify_reg(g::GPIOC_BASE + g::AFRH, 0x000F_FFFF, 0);
            modify_reg(g::GPIOC_BASE + g::PUPDR, 0x03FF_0000, 0);

            modify_reg(g::GPIOD_BASE + g::MODER, 0b11 << 4, 0);
            modify_reg(g::GPIOD_BASE + g::AFRL, 0xF << 8, 0);
            modify_reg(g::GPIOD_BASE + g::PUPDR, 0b11 << 4, 0);
        }
    }

    #[inline(never)]
    fn send_cmd(&self, idx: u8, arg: u32, resp_type: RespType, resp: &mut [u32; 4]) -> bool {
        if (idx & 0x80) != 0 {
            // ACMD: prefix with CMD55(RCA)
            if !self.send_cmd(55, self.rca, RespType::Short, resp) || (resp[0] & 0x0000_0020) == 0 {
                return false;
            }
        }

        let cmd_idx = (idx as u32) & s::CMD_INDEX_MASK;
        let mut cmd = s::CMD_CPSMEN | cmd_idx;
        match resp_type {
            RespType::None => {}
            RespType::Short => cmd |= s::CMD_WAITRESP_SHORT,
            RespType::Long => cmd |= s::CMD_WAITRESP_LONG,
        }

        unsafe {
            write_reg(s::ICR, s::ICR_CMD_FLAGS);
            dsb();
            write_reg(s::ARG, arg);
            write_reg(s::CMD, cmd);

            while (read_reg(s::STA) & s::STA_CMDACT) != 0 {}

            if resp_type == RespType::None {
                return (read_reg(s::STA) & s::STA_CMDSENT) != 0;
            }

            let mut sta;
            loop {
                sta = read_reg(s::STA);
                if (sta & (s::STA_CMDREND | s::STA_CTIMEOUT | s::STA_CCRCFAIL)) != 0 {
                    break;
                }
            }

            if (sta & s::STA_CTIMEOUT) != 0 {
                return false;
            }

            if (sta & s::STA_CCRCFAIL) != 0 && cmd_idx != 1 && cmd_idx != 12 && cmd_idx != 41 {
                return false;
            }

            resp[0] = read_reg(s::RESP1);
            if resp_type == RespType::Long {
                resp[1] = read_reg(s::RESP2);
                resp[2] = read_reg(s::RESP3);
                resp[3] = read_reg(s::RESP4);
            }
        }
        true
    }

    fn check_ready(&self, timeout_ms: u32) -> bool {
        let mut resp = [0u32; 4];
        timer_start_ms(timeout_ms);
        while !timer_elapsed() {
            if self.send_cmd(13, self.rca, RespType::Short, &mut resp) && (resp[0] & 0x0100) != 0 {
                return true;
            }
        }
        false
    }

    /// Initializes the MicroSD card (SDv1, SDv2, SDHC/SDXC, or MMC) and enables 12 MHz 4-bit mode.
    pub fn init(&mut self) -> Result<(), FatError> {
        let mut resp = [0u32; 4];
        self.rca = 0;
        self.card_type = 0;
        self.initialized = false;
        Self::hw_init();

        if !self.send_cmd(0, 0, RespType::None, &mut resp) {
            self.deinit();
            return Err(FatError::IoError);
        }

        // Wait up to ~1 second (4 x 250 ms) for card power-up ready
        let mut timeouts = 4u8;
        timer_start_ms(250);

        if self.send_cmd(8, 0x1AA, RespType::Short, &mut resp) && (resp[0] & 0xFFF) == 0x1AA {
            // SD v2 / SDHC / SDXC
            loop {
                if self.send_cmd(41 | 0x80, 0x40FF_8000, RespType::Short, &mut resp)
                    && (resp[0] & BIT31) != 0
                {
                    self.card_type = if (resp[0] & BIT30) != 0 {
                        CT_SD2 | CT_BLOCK
                    } else {
                        CT_SD2
                    };
                    break;
                }
                if timer_elapsed() {
                    timeouts -= 1;
                    if timeouts == 0 {
                        self.deinit();
                        return Err(FatError::IoError);
                    }
                    timer_start_ms(250);
                }
            }
        } else {
            // SD v1 or MMC
            let init_cmd = if self.send_cmd(41 | 0x80, 0x00FF_8000, RespType::Short, &mut resp) {
                self.card_type = CT_SD1;
                41 | 0x80
            } else {
                self.card_type = CT_MMC;
                1
            };

            loop {
                if self.send_cmd(init_cmd, 0x00FF_8000, RespType::Short, &mut resp)
                    && (resp[0] & BIT31) != 0
                {
                    break;
                }
                if timer_elapsed() {
                    timeouts -= 1;
                    if timeouts == 0 {
                        self.deinit();
                        return Err(FatError::IoError);
                    }
                    timer_start_ms(250);
                }
            }
        }

        // CMD2: All send CID -> enter ident state
        if !self.send_cmd(2, 0, RespType::Long, &mut resp) {
            self.deinit();
            return Err(FatError::IoError);
        }

        // CMD3: Get/assign RCA -> enter standby state
        if (self.card_type & CT_SDC) != 0 {
            if !self.send_cmd(3, 0, RespType::Short, &mut resp) {
                self.deinit();
                return Err(FatError::IoError);
            }
            self.rca = resp[0] & 0xFFFF_0000;
        } else {
            self.rca = 1 << 16;
            if !self.send_cmd(3, self.rca, RespType::Short, &mut resp) {
                self.deinit();
                return Err(FatError::IoError);
            }
        }

        // CMD9 (CSD) + CMD7 (Select card -> enter transfer state)
        if !self.send_cmd(9, self.rca, RespType::Long, &mut resp)
            || !self.send_cmd(7, self.rca, RespType::Short, &mut resp)
        {
            self.deinit();
            return Err(FatError::IoError);
        }

        // Non-SDHC cards require explicit 512-byte block length (CMD16)
        if (self.card_type & CT_BLOCK) == 0
            && (!self.send_cmd(16, 512, RespType::Short, &mut resp)
                || (resp[0] & 0xFDF9_0000) != 0)
        {
            self.deinit();
            return Err(FatError::IoError);
        }

        // Switch SD cards to 4-bit wide bus (ACMD6 arg=2)
        let mut clkcr = unsafe { read_reg(s::CLKCR) };
        if (self.card_type & CT_SDC) != 0 {
            if !self.send_cmd(6 | 0x80, 2, RespType::Short, &mut resp)
                || (resp[0] & 0xFDF9_0000) != 0
            {
                self.deinit();
                return Err(FatError::IoError);
            }
            clkcr = (clkcr & !s::CLKCR_WIDBUS_MASK) | s::CLKCR_WIDBUS_4B;
        }

        // Raise clock to 12 MHz (48 MHz / (2 + 2)) for C64-bus-safe polled reads
        unsafe {
            write_reg(s::CLKCR, (clkcr & !s::CLKCR_CLKDIV_MASK) | 2);
        }
        delay_us(7);

        self.initialized = true;
        Ok(())
    }

    fn read_single_block_once(&mut self, card_addr: u32, buf: &mut [u8; 512]) -> bool {
        let mut resp = [0u32; 4];
        unsafe {
            write_reg(s::ICR, s::ICR_DATA_FLAGS);
            write_reg(s::DLEN, 512);
            write_reg(
                s::DCTRL,
                s::DCTRL_DBLOCKSIZE_512 | s::DCTRL_DTDIR_READ | s::DCTRL_DTEN,
            );
            dsb();
        }

        if !self.send_cmd(17, card_addr, RespType::Short, &mut resp)
            || (resp[0] & 0xC058_0000) != 0
        {
            self.last_sta = unsafe { read_reg(s::STA) } | 0x4000_0000;
            unsafe {
                write_reg(s::DCTRL, 0);
                delay_us(2);
            }
            return false;
        }

        let dst = buf.as_mut_ptr() as *mut u32;
        let mut word_idx = 0usize;
        let mut sta;
        unsafe {
            loop {
                sta = read_reg(s::STA);
                if (sta & s::STA_RXDAVL) != 0 && word_idx < 128 {
                    // Direct 32-bit store avoids memcpy calls inside the 12 MHz FIFO loop.
                    core::ptr::write_unaligned(dst.add(word_idx), read_reg(s::FIFO));
                    word_idx += 1;
                }
                if (sta & (s::STA_DATAEND | s::STA_TRX_ERRORS)) != 0 {
                    break;
                }
            }

            // Drain any residual words in the hardware FIFO
            while (read_reg(s::STA) & s::STA_RXDAVL) != 0 && word_idx < 128 {
                core::ptr::write_unaligned(dst.add(word_idx), read_reg(s::FIFO));
                word_idx += 1;
            }
        }

        self.last_sta = sta;
        if (sta & s::STA_TRX_ERRORS) != 0 || word_idx != 128 {
            unsafe {
                write_reg(s::DCTRL, 0);
                delay_us(2);
            }
            return false;
        }
        true
    }
}

impl BlockDevice for SdioCard {
    fn read_sector(&mut self, lba: u32, buf: &mut [u8; 512]) -> Result<(), FatError> {
        if !self.initialized {
            return Err(FatError::IoError);
        }
        gpio::led_toggle();

        let card_addr = if (self.card_type & CT_BLOCK) != 0 {
            lba
        } else {
            lba.checked_mul(512).ok_or(FatError::IoError)?
        };

        for _retry in 0..10 {
            if !self.check_ready(500) {
                self.last_sta = unsafe { read_reg(s::STA) } | 0x8000_0000;
                gpio::led_on();
                return Err(FatError::IoError);
            }
            if self.read_single_block_once(card_addr, buf) {
                gpio::led_on();
                return Ok(());
            }
        }
        gpio::led_on();
        Err(FatError::IoError)
    }
}
