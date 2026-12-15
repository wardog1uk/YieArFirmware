; YieArFirmware C64 Launcher PRG Startup (Standalone Testing)
;
; Self-contained BASIC SYS stub and startup requiring no external cc65 c64.lib.

.export __STARTUP__ : absolute = 1
.export _prg_soft_reset
.import _main
.import __RAM_START__, __RAM_SIZE__
.import __BSS_RUN__, __BSS_SIZE__
.import __DATA_LOAD__, __DATA_RUN__, __DATA_SIZE__
.importzp sp, ptr1, ptr2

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

        ; Zero BSS segment
        jsr zero_bss

        ; Copy initialized DATA into RAM
        jsr copy_data

        ; Initialize cc65 C parameter stack pointer to top of $C000..$CFFF RAM
        lda #<(__RAM_START__ + __RAM_SIZE__)
        sta sp
        lda #>(__RAM_START__ + __RAM_SIZE__)
        sta sp + 1

        cli

        ; Switch to mixed-case PETSCII charset (matches cartridge crt0.s)
        lda #$0E
        jsr BSOUT

        jsr _main

halt_loop:
        jmp halt_loop

zero_bss:
        lda #<__BSS_RUN__
        sta ptr1
        lda #>__BSS_RUN__
        sta ptr1 + 1
        ldy #$00
        lda #$00
        ldx #>__BSS_SIZE__
        beq @zb_rem
@zb_page:
        sta (ptr1), y
        iny
        bne @zb_page
        inc ptr1 + 1
        dex
        bne @zb_page
@zb_rem:
        ldx #<__BSS_SIZE__
        beq @zb_done
@zb_tail:
        sta (ptr1), y
        iny
        dex
        bne @zb_tail
@zb_done:
        rts

copy_data:
        lda #<__DATA_LOAD__
        sta ptr1
        lda #>__DATA_LOAD__
        sta ptr1 + 1
        lda #<__DATA_RUN__
        sta ptr2
        lda #>__DATA_RUN__
        sta ptr2 + 1
        ldy #$00
        ldx #>__DATA_SIZE__
        beq @cd_rem
@cd_page:
        lda (ptr1), y
        sta (ptr2), y
        iny
        bne @cd_page
        inc ptr1 + 1
        inc ptr2 + 1
        dex
        bne @cd_page
@cd_rem:
        ldx #<__DATA_SIZE__
        beq @cd_done
@cd_tail:
        lda (ptr1), y
        sta (ptr2), y
        iny
        dex
        bne @cd_tail
@cd_done:
        rts
