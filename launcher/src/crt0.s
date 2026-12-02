; YieArFlash Milestone 0 Minimal 16 KB C64 Launcher Stub
;
; Places the 20-byte stock KungFuFlash PETSCII compatibility marker at offset 0x0000
; (.upd offset 0xC000) and provides the real Ultimax -> 16K mode boot trampoline.

EASYFLASH_CONTROL = $DE02
EASYFLASH_LED     = $80
EASYFLASH_16K     = $07

; ------------------------------------------------------------------------
; 0x0000..0x0013 (.upd 0xC000..0xC013): 20-byte PETSCII compatibility marker
; Decoded by stock KungFuFlash upd_load() via petscii_to_ascii() -> "Kung Fu Flash Y0.1 "
; ------------------------------------------------------------------------
        .segment "LOWCODE"
fw_compat_marker:
        .asciiz "Kung Fu Flash Y0.1 "

; ------------------------------------------------------------------------
; 16K Cartridge Entrypoint (Milestone 0 stub; expanded in Milestone 1)
; ------------------------------------------------------------------------
        .segment "CODE"
cold_start:
        ; Visual heartbeat placeholder until Milestone 1 C64 bus & UI are online
        lda #$06                ; Blue background
        sta $D021
        lda #$0E                ; Light blue border
        sta $D020
@halt:
        jmp @halt

; ------------------------------------------------------------------------
; Ultimax Reset Entrypoint ($FB00..$FFF9)
; Executed directly from the 6502 hardware reset vector in Ultimax mode.
; ------------------------------------------------------------------------
        .segment "ULTIMAX"
ultimax_reset:
        sei
        ldx #$FF
        txs
        cld

        ; Enable VIC-II RAM refresh
        lda #$08
        sta $D016

        ; Touch stack page RAM to stabilize DRAM after power-on
        lda #$00
@ram_warmup:
        sta $0100, x
        dex
        bne @ram_warmup

        ; Copy 16K switch trampoline to bottom of stack ($0100)
        ldx #(trampoline_end - trampoline) - 1
@copy_tramp:
        lda trampoline, x
        sta $0100, x
        dex
        bpl @copy_tramp

        lda #(EASYFLASH_16K | EASYFLASH_LED)
        jmp $0100

trampoline:
        sta EASYFLASH_CONTROL
        jmp cold_start
trampoline_end:

dummy_vector:
        inc $D020
        jmp dummy_vector

; ------------------------------------------------------------------------
; 6502 Hardware Vectors ($FFFA..$FFFF)
; ------------------------------------------------------------------------
        .segment "VECTORS"
        .word dummy_vector      ; NMI
        .word ultimax_reset     ; RESET
        .word dummy_vector      ; IRQ/BRK
