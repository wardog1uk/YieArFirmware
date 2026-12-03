#ifndef YIEARFIRMWARE_TYPES_H
#define YIEARFIRMWARE_TYPES_H

typedef unsigned char uint8_t;
typedef signed char int8_t;
typedef unsigned short uint16_t;

/* C64 <-> STM32 mailbox protocol constants (must match kff-core::protocol) */
#define KFF_ID_VALUE   0x2A
#define CMD_NONE       0x00
#define CMD_SYNC       0x55
#define CMD_STATUS     0x56
#define REPLY_OK       0x80
#define REPLY_RESET    0x8C
#define REPLY_PING     0x8D

/* Hardware & mailbox routines implemented in src/comm.s */
uint8_t __fastcall__ kff_read_id(void);
uint8_t __fastcall__ kff_ram_test(uint8_t val);
uint8_t __fastcall__ kff_wait_cmd(uint8_t prev_reply);
void __fastcall__ kff_write_reply(uint8_t reply);
uint8_t __fastcall__ kff_read_byte(void);
void __fastcall__ kff_write_byte(uint8_t byte);
uint8_t __fastcall__ c64_getin(void);
void __fastcall__ c64_chrout(uint8_t ch);

#endif
