/*
 * YieArFirmware Linker Script for STM32F405RGT6 (KungFuFlash Rev 1/2)
 *
 * Physical memory map (ST RM0090):
 *   - Internal Flash: 1 MB @ 0x0800_0000
 *       Sectors 0..2 (48 KB): STM32 firmware image (.upd 0x0000..0xBFFF)
 *       Sector  3    (16 KB): C64 Launcher ROM     (.upd 0xC000..0xFFFF)
 *       Sectors 4..11(960KB): CRT flash banks 4..63 (64 KB + 7 x 128 KB)
 *   - SRAM1 (112 KB @ 0x2000_0000, DMA-accessible, aliased to 0x0000_0000):
 *       0x2000_0000..0x2000_BFFF (48 KB): Boot-copied firmware execution
 *       0x2000_C000..0x2001_BFFF (64 KB): SRAM1_DAT (dat_buffer)
 *   - SRAM2 (16 KB @ 0x2001_C000, DMA-accessible, NOT aliased at 0x0000_0000):
 *       0x2001_C000..0x2001_FFFF (16 KB): SRAM2_SCRATCH (scratch_buf / DMA bounce)
 *   - CCMRAM (64 KB @ 0x1000_0000, CPU D-bus only, NOT DMA-accessible):
 *       0x1000_0000..0x1000_7FFF (32 KB): CCMRAM_CRT (.uninit crt_ram_buf)
 *       0x1000_8000..0x1000_FFFF (32 KB): CCMRAM_SYS (.data + .bss + stack)
 */

ENTRY(Reset_Handler)

_estack = 0x10010000;
_Min_Stack_Size = 0x2000; /* Guaranteed >= 8 KB stack headroom in CCMRAM_SYS */

MEMORY
{
    FLASH_FW      (rx)  : ORIGIN = 0x00000000, LENGTH = 48K
    SRAM1_DAT     (rw)  : ORIGIN = 0x2000C000, LENGTH = 64K
    SRAM2_SCRATCH (rw)  : ORIGIN = 0x2001C000, LENGTH = 16K
    CCMRAM_CRT    (rw)  : ORIGIN = 0x10000000, LENGTH = 32K
    CCMRAM_SYS    (rw)  : ORIGIN = 0x10008000, LENGTH = 32K
}

SECTIONS
{
    .isr_vector ORIGIN(FLASH_FW) : ALIGN(4)
    {
        KEEP(*(.isr_vector))
        . = ALIGN(4);
    } > FLASH_FW

    .text : ALIGN(4)
    {
        *(.text.Reset_Handler)
        *(.text .text.*)
        . = ALIGN(4);
        _etext = .;
    } > FLASH_FW

    .rodata : ALIGN(4)
    {
        *(.rodata .rodata.*)
        . = ALIGN(4);
        _erodata = .;
    } > FLASH_FW

    /* Initialized .data: lives in CCMRAM_SYS at runtime, LMA stored in FLASH_FW */
    _sidata = LOADADDR(.data);
    .data : ALIGN(4)
    {
        _sdata = .;
        *(.data .data.*)
        . = ALIGN(4);
        _edata = .;
    } > CCMRAM_SYS AT > FLASH_FW

    /* End of loadable firmware image inside 48 KB window */
    _fw_end = LOADADDR(.data) + SIZEOF(.data);

    /* Zero-initialized .bss in CCMRAM_SYS */
    .bss (NOLOAD) : ALIGN(4)
    {
        _sbss = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4);
        _ebss = .;
    } > CCMRAM_SYS

    /* Reserve minimum stack region to assert compile/link-time stack headroom */
    ._stack_guard (NOLOAD) : ALIGN(8)
    {
        . = . + _Min_Stack_Size;
        . = ALIGN(8);
        _stack_guard_end = .;
    } > CCMRAM_SYS

    /* Uninitialized 32 KB cartridge/freezer RAM in lower CCMRAM */
    .ccm_crt (NOLOAD) : ALIGN(4)
    {
        _sccm_crt = .;
        KEEP(*(.ccm_crt .ccm_crt.*))
        . = ALIGN(4);
        _eccm_crt = .;
    } > CCMRAM_CRT

    /* Uninitialized 64 KB DMA-capable data buffer in upper SRAM1 */
    .sram1_dat (NOLOAD) : ALIGN(4)
    {
        _ssram1_dat = .;
        KEEP(*(.sram1_dat .sram1_dat.*))
        . = ALIGN(4);
        _esram1_dat = .;
    } > SRAM1_DAT

    /* Uninitialized 16 KB DMA-capable scratch/bounce buffer in SRAM2 */
    .sram2_scratch (NOLOAD) : ALIGN(4)
    {
        _ssram2_scratch = .;
        KEEP(*(.sram2_scratch .sram2_scratch.*))
        . = ALIGN(4);
        _esram2_scratch = .;
    } > SRAM2_SCRATCH

    /DISCARD/ :
    {
        *(.ARM.exidx .ARM.exidx.*)
        *(.ARM.extab .ARM.extab.*)
        *(.eh_frame)
    }
}

/* Link-time invariants & memory-overlap assertions */
ASSERT(SIZEOF(.isr_vector) == 392, "STM32F405 vector table must be exactly 98 entries (392 bytes)")
ASSERT(_fw_end <= ORIGIN(FLASH_FW) + LENGTH(FLASH_FW), "Firmware image exceeds hard 48 KB ceiling")
ASSERT(_stack_guard_end <= ORIGIN(CCMRAM_SYS) + LENGTH(CCMRAM_SYS), "CCMRAM_SYS overflow: insufficient stack headroom")
ASSERT(_eccm_crt <= ORIGIN(CCMRAM_CRT) + LENGTH(CCMRAM_CRT), "CCMRAM_CRT exceeds 32 KB")
ASSERT(_esram1_dat <= ORIGIN(SRAM1_DAT) + LENGTH(SRAM1_DAT), "SRAM1_DAT exceeds 64 KB")
ASSERT(_esram2_scratch <= ORIGIN(SRAM2_SCRATCH) + LENGTH(SRAM2_SCRATCH), "SRAM2_SCRATCH exceeds 16 KB")
