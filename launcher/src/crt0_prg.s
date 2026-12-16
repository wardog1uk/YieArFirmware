; YieArFirmware C64 Launcher PRG Startup (Standalone Testing)
;
; Self-contained BASIC SYS stub and startup requiring no external cc65 c64.lib.

.export __STARTUP__ : absolute = 1
.export _prg_soft_reset
.import _main, init_c_runtime

BSOUT   = $FFD2

; ------------------------------------------------------------------------
; 2-byte PRG load address header ($0801)
; ------------------------------------------------------------------------
        .segment "LOADADDR"
        .word $0801

; ------------------------------------------------------------------------
; BASIC stub: 10 SYS 2061 ($080D)
; ------------------------------------------------------------------------
        .segment "STARTUP"
basic_stub:
        .word @next_line        ; Pointer to next BASIC line ($080B)
        .word 10                ; Line number 10
        .byte $9E               ; BASIC token: SYS
        .byte "2061"            ; Address of prg_start ($080D)
        .byte $00               ; End of BASIC line
@next_line:
        .word $0000             ; End of BASIC program

_prg_soft_reset:
prg_start:
        .assert prg_start = 2061, error, "BASIC stub SYS address must match prg_start"

        sei
        ldx #$FF
        txs
        cld

        ; Disable blinking BASIC cursor and flush keyboard queue
        lda #$01
        sta $CC
        lda #$00
        sta $C6

        ; Zero BSS, copy initialized DATA to RAM, and set cc65 C parameter stack pointer
        jsr init_c_runtime

        cli

        ; Switch to mixed-case PETSCII charset (matches cartridge crt0.s)
        lda #$0E
        jsr BSOUT

        jsr _main

halt_loop:
        jmp halt_loop
