; KFF / YieArFirmware hardware $DE00..$DE09 mailbox I/O routines (cartridge ROM build).

.importzp tmp1
.export _kff_read_id, _kff_ram_test, _kff_wait_cmd, _kff_write_reply
.export _kff_read_byte, _kff_write_byte

KFF_DATA     = $DE00
KFF_COMMAND  = $DE01
KFF_RAM_TEST = $DE03
KFF_ID       = $DE09

        .segment "CODE"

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
