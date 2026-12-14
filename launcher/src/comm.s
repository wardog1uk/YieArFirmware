; Self-contained cc65 minimal runtime helpers + C64/KFF mailbox I/O routines.

.exportzp sp, c_sp, sreg, regsave, regbank
.exportzp ptr1, ptr2, ptr3, ptr4, tmp1, tmp2, tmp3, tmp4
.export pusha, popa, pushax, popax, incsp1, incsp2, incsp4, incsp5, incsp6, incsp7
.export decsp2, ldax0sp, ldaxysp, ldaxi, ldptr10sp, ldptr1ysp, stax0sp, staxysp
.export addysp, addeq0sp, addeqysp, incax1, incax3, incaxy, decaxy, aslax1, shrax4, staspidx, subeq0sp
.export _kff_read_id, _kff_ram_test, _kff_wait_cmd, _kff_write_reply
.export _kff_read_byte, _kff_write_byte, _c64_getin, _c64_chrout

KFF_DATA     = $DE00
KFF_COMMAND  = $DE01
KFF_RAM_TEST = $DE03
KFF_ID       = $DE09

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

; --- KFF / YieArFirmware $DE00..$DE09 Mailbox Routines ---

; uint8_t __fastcall__ kff_read_id(void);
_kff_read_id:
        lda KFF_ID
        ldx #$00
        rts

; uint8_t __fastcall__ kff_ram_test(uint8_t val);
_kff_ram_test:
        sta KFF_RAM_TEST
        lda KFF_RAM_TEST
        ldx #$00
        rts

; uint8_t __fastcall__ kff_wait_cmd(uint8_t prev_reply);
_kff_wait_cmd:
        sta tmp1
@wait:
        lda KFF_COMMAND
        cmp tmp1
        beq @wait
        ldx #$00
        rts

; void __fastcall__ kff_write_reply(uint8_t reply);
_kff_write_reply:
        sta KFF_COMMAND
        rts

; uint8_t __fastcall__ kff_read_byte(void);
_kff_read_byte:
        lda KFF_DATA
        ldx #$00
        rts

; void __fastcall__ kff_write_byte(uint8_t byte);
_kff_write_byte:
        sta KFF_DATA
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
