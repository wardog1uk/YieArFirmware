#ifndef YIEARFIRMWARE_TYPES_H
#define YIEARFIRMWARE_TYPES_H

#include "kff_protocol.h"

typedef unsigned char uint8_t;
typedef signed char int8_t;
typedef unsigned short uint16_t;

/* Hardware & Mailbox routines: src/comm.s (CRT) or src/mock_stm32.c (PRG) */
uint8_t __fastcall__ kff_read_id(void);
uint8_t __fastcall__ kff_ram_test(uint8_t val);
uint8_t __fastcall__ kff_wait_cmd(uint8_t prev_reply);
void __fastcall__ kff_write_reply(uint8_t reply);
uint8_t __fastcall__ kff_read_byte(void);
void __fastcall__ kff_write_byte(uint8_t byte);
uint8_t __fastcall__ c64_getin(void);
void __fastcall__ c64_chrout(uint8_t ch);
uint8_t __fastcall__ c64_petscii_to_scr(uint8_t c);

#endif
