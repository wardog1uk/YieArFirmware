; YieArFirmware Milestone 1 C64 Launcher Startup & Ultimax Trampoline
;
; Self-contained startup requiring no external cc65 c64.lib.

.export __STARTUP__ : absolute = 1
.import _main
.import __RAM_START__, __RAM_SIZE__
.import __BSS_RUN__, __BSS_SIZE__
.import __DATA_LOAD__, __DATA_RUN__, __DATA_SIZE__
.importzp sp, ptr1, ptr2

IOINIT  = $FF84
RESTOR  = $FF8A
CINT    = $FF81
BSOUT   = $FFD2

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
; 16K Cartridge Startup
; ------------------------------------------------------------------------
        .segment "CODE"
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

        ; Zero BSS segment
        jsr zero_bss

        ; Copy initialized DATA from ROM to RAM
        jsr copy_data

        ; Initialize cc65 C parameter stack pointer to top of $C000..$CFFF RAM
        lda #<(__RAM_START__ + __RAM_SIZE__)
        sta sp
        lda #>(__RAM_START__ + __RAM_SIZE__)
        sta sp + 1

        cli
        jsr _main

halt_loop:
        jmp halt_loop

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

zero_bss:
        lda #<__BSS_RUN__
        sta ptr1
        lda #>__BSS_RUN__
        sta ptr1 + 1
        ldx #>__BSS_SIZE__
        ldy #$00
        lda #$00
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
        ldx #>__DATA_SIZE__
        ldy #$00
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
