; Self-contained cc65 minimal runtime helpers + C64 KERNAL I/O wrappers.

.exportzp sp, c_sp, sreg, regsave, regbank
.exportzp ptr1, ptr2, ptr3, ptr4, tmp1, tmp2, tmp3, tmp4
.export pusha, popa, pushax, popax, pushw, incsp1, incsp2, incsp4, incsp5, incsp6, incsp7
.export decsp2, ldax0sp, ldaxysp, ldaxi, ldptr10sp, ldptr1ysp, stax0sp, staxysp
.export addysp, addeq0sp, addeqysp, incax1, incax2, incax3, incaxy, decax1, decaxy, aslax1, shrax4, staspidx, subeq0sp
.export _c64_getin, _c64_chrout
.export init_c_runtime
.import __RAM_START__, __RAM_SIZE__
.import __BSS_RUN__, __BSS_SIZE__
.import __DATA_LOAD__, __DATA_RUN__, __DATA_SIZE__

BSOUT        = $FFD2
GETIN        = $FFE4

        .segment "ZEROPAGE"
sp:
c_sp:    .res 2
sreg:    .res 2
regsave: .res 4
ptr1:    .res 2
ptr2:    .res 2
ptr3:    .res 2
ptr4:    .res 2
tmp1:    .res 1
tmp2:    .res 1
tmp3:    .res 1
tmp4:    .res 1
regbank: .res 6

        .segment "CODE"

; --- Minimal cc65 software stack & ALU helpers ---
pusha:
        ldy sp
        beq @pa_dec_hi
        dec sp
        ldy #$00
        sta (sp), y
        rts
@pa_dec_hi:
        dec sp + 1
        dec sp
        sta (sp), y
        rts

popa:
        ldy #$00
        lda (sp), y
        inc sp
        beq @poa_inc_hi
        rts
@poa_inc_hi:
        inc sp + 1
        rts

pushax:
        pha
        lda sp
        sec
        sbc #$02
        sta sp
        bcs @pax_ok
        dec sp + 1
@pax_ok:
        ldy #$01
        txa
        sta (sp), y
        pla
        dey
        sta (sp), y
        rts

popax:
        ldy #$01
        lda (sp), y
        tax
        dey
        lda (sp), y
        jmp incsp2

pushw:
        jsr ldaxi
        jmp pushax

ldax0sp:
        ldy #$01
ldaxysp:
        lda (sp), y
        tax
        dey
        lda (sp), y
        rts

ldaxi:
        sta ptr1
        stx ptr1 + 1
        ldy #$01
        lda (ptr1), y
        tax
        dey
        lda (ptr1), y
        rts

ldptr10sp:
        ldy #$01
ldptr1ysp:
        lda (sp), y
        sta ptr1 + 1
        dey
        lda (sp), y
        sta ptr1
        rts

stax0sp:
        ldy #$00
staxysp:
        sta (sp), y
        iny
        pha
        txa
        sta (sp), y
        pla
        rts

incsp1:
        inc sp
        beq @i1_hi
        rts
@i1_hi:
        inc sp + 1
        rts

incsp2:
        inc sp
        beq @i2_hi1
        inc sp
        beq @i2_hi2
        rts
@i2_hi1:
        inc sp
@i2_hi2:
        inc sp + 1
        rts

incsp4:
        ldy #$04
        jmp addysp

incsp5:
        ldy #$05
        jmp addysp

incsp6:
        ldy #$06
        jmp addysp

incsp7:
        ldy #$07
        jmp addysp

decsp2:
        lda sp
        sec
        sbc #$02
        sta sp
        bcs @d2_done
        dec sp + 1
@d2_done:
        rts

addysp:
        pha
        clc
        tya
        adc sp
        sta sp
        bcc @ays_done
        inc sp + 1
@ays_done:
        pla
        rts

incax1:
        clc
        adc #$01
        bcc @ia1_done
        inx
@ia1_done:
        rts

incax2:
        clc
        adc #$02
        bcc @ia2_done
        inx
@ia2_done:
        rts

incax3:
        clc
        adc #$03
        bcc @ia3_done
        inx
@ia3_done:
        rts

incaxy:
        sty tmp1
        clc
        adc tmp1
        bcc @iay_done
        inx
@iay_done:
        rts

decax1:
        sec
        sbc #$01
        bcs @da1_done
        dex
@da1_done:
        rts

decaxy:
        sty tmp1
        sec
        sbc tmp1
        bcs @day_done
        dex
@day_done:
        rts

aslax1:
        asl a
        pha
        txa
        rol a
        tax
        pla
        rts

shrax4:
        sta tmp1
        txa
        lsr a
        ror tmp1
        lsr a
        ror tmp1
        lsr a
        ror tmp1
        lsr a
        ror tmp1
        tax
        lda tmp1
        rts

; Stores A at (*(uint16_t*)sp)[Y], then pops 2 bytes from sp
staspidx:
        pha
        sty tmp1
        ldy #$00
        lda (sp), y
        sta ptr1
        iny
        lda (sp), y
        sta ptr1 + 1
        ldy tmp1
        pla
        sta (ptr1), y
        jmp incsp2

; Adds 16-bit (X:A) to 16-bit value at (sp)+Y; returns new value in (X:A)
addeq0sp:
        ldy #$00
addeqysp:
        clc
        adc (sp), y
        sta (sp), y
        pha
        iny
        txa
        adc (sp), y
        sta (sp), y
        tax
        pla
        rts

; Subtracts 16-bit (X:A) from 16-bit value at (sp); returns new value in (X:A)
subeq0sp:
        pha
        ldy #$00
        lda (sp), y
        sta tmp1
        pla
        eor #$FF
        sec
        adc tmp1
        sta (sp), y
        pha
        txa
        eor #$FF
        iny
        adc (sp), y
        sta (sp), y
        tax
        pla
        rts

; --- C64 KERNAL Wrappers ---

; uint8_t __fastcall__ c64_getin(void);
_c64_getin:
        jsr GETIN
        ldx #$00
        rts

; void __fastcall__ c64_chrout(uint8_t ch);
_c64_chrout:
        jmp BSOUT

; --- Shared C Runtime Startup (called by both crt0.s and crt0_prg.s) ---
; Zeroes BSS, copies initialized DATA from load address to RAM, and sets C stack pointer `sp`.
init_c_runtime:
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
        lda #<(__RAM_START__ + __RAM_SIZE__)
        sta sp
        lda #>(__RAM_START__ + __RAM_SIZE__)
        sta sp + 1
        rts
