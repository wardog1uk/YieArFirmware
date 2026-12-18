; YieArFirmware Milestone 1 C64 Launcher Startup & Ultimax Trampoline
;
; Self-contained startup requiring no external cc65 c64.lib.

.export __STARTUP__ : absolute = 1
.import _main, init_c_runtime

IOINIT  = $FF84
RESTOR  = $FF8A
CINT    = $FF81
BSOUT   = $FFD2

EASYFLASH_CONTROL = $DE02
EASYFLASH_LED     = $80
EASYFLASH_16K     = $07

; ------------------------------------------------------------------------
; 0x0000..0x0013 (.upd 0xC000..0xC013): 20-byte PETSCII compatibility marker
; Decoded by stock KungFuFlash upd_load() via petscii_to_ascii() -> "Kung Fu Flash/YieAr"
; ------------------------------------------------------------------------
        .segment "LOWCODE"
fw_compat_marker:
        .asciiz "Kung Fu Flash/YieAr"
        .assert (* - fw_compat_marker) = 20, error, "fw_compat_marker must be 20 bytes"

; ------------------------------------------------------------------------
; 0x0014..0x001C: Virtual CBM80 cartridge autostart header
; KffMenuState remaps C64 $8000..$8008 reads here so a C64-side reset while
; in 16K mode (e.g. Commodore 64 Ultimate's post-release internal reset)
; re-enters the Launcher cleanly while 0x0000..0x0013 stays untouched for .upd.
; ------------------------------------------------------------------------
cbm80_header:
        .word cbm80_cold_start
        .word cbm80_warm_start
        .byte $C3, $C2, $CD, $38, $30   ; "CBM80"

; ------------------------------------------------------------------------
; 16K Cartridge Startup
; ------------------------------------------------------------------------
        .segment "CODE"
cbm80_cold_start:
        sei
        ldx #$FF
        txs
        cld
        lda #(EASYFLASH_16K | EASYFLASH_LED)
        sta EASYFLASH_CONTROL           ; Signal 16K-mode C64 reset to STM32

cold_start:
        ldx #$00
        stx $D016               ; 38 columns during init

        jsr IOINIT              ; Initialize CIA/SID/VIC I/O
        jsr init_memory         ; Fast replacement for KERNAL RAMTAS
        jsr RESTOR              ; Restore KERNAL vectors
        jsr CINT                ; Initialize screen editor

        ; Switch to mixed-case PETSCII charset
        lda #$0E
        jsr BSOUT

        ; Zero BSS, copy initialized DATA to RAM, and set cc65 C parameter stack pointer
        jsr init_c_runtime

        cli
        jsr _main

halt_loop:
        jmp halt_loop

; Safe KERNAL NMI/RESTORE handler (KERNAL $FE47 pushed A, X, Y before JMP ($8002))
cbm80_warm_start:
        pla
        tay
        pla
        tax
        pla
        rti

; Fast replacement for KERNAL $FF87
init_memory:
        lda #$00
        tay
@clr:
        sta $0002, y
        sta $0200, y
        sta $0300, y
        iny
        bne @clr
        lda #$3C
        sta $B2
        lda #$03
        sta $B3
        lda #$A0
        sta $C2
        sta $0284
        lda #$08
        sta $0282
        lda #$04
        sta $0288
        rts

; ------------------------------------------------------------------------
; Ultimax Reset Entrypoint ($FB00..$FFF9)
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
