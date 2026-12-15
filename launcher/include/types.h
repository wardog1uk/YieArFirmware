#ifndef YIEARFIRMWARE_TYPES_H
#define YIEARFIRMWARE_TYPES_H

typedef unsigned char uint8_t;
typedef signed char int8_t;
typedef unsigned short uint16_t;

/* C64 <-> STM32 mailbox protocol constants (must match kff-core::protocol) */
#define KFF_ID_VALUE        0x2A

#define CMD_NONE            0x00
#define CMD_MESSAGE         0x01
#define CMD_WARNING         0x02
#define CMD_UPD_FLASHING    0x03
#define CMD_DIR_PAGE        0x0A
#define CMD_UPD_CONFIRM     0x0B
#define CMD_WAIT_RESET      0x0C
#define CMD_SYNC            0x55
#define CMD_STATUS          0x56

#define REPLY_OK            0x80
#define REPLY_CANCEL        0x81
#define REPLY_CONFIRM_OK    0x82
#define REPLY_DIR_UP        0x84
#define REPLY_DIR_PREV      0x85
#define REPLY_SELECT        0x86
#define REPLY_DIR_NEXT      0x87
#define REPLY_RESET         0x8C
#define REPLY_PING          0x8D
#define REPLY_STATUS        0x8E

#define DIR_FLAG_HAS_PREV   0x01
#define DIR_FLAG_HAS_NEXT   0x02
#define DIR_FLAG_IN_SUBDIR  0x04
#define DIR_FLAG_IS_NTSC    0x08
#define DIR_FLAG_IS_FAT32   0x10

#define PAGE_ENTRIES        16
#define ROW_WIDTH           38
#define PATH_DISPLAY_WIDTH  32
#define FW_NAME_SIZE        20

/* Hardware & mailbox routines: src/comm.s (CRT) or src/mock_stm32.c (PRG) */
uint8_t __fastcall__ kff_read_id(void);
uint8_t __fastcall__ kff_ram_test(uint8_t val);
uint8_t __fastcall__ kff_wait_cmd(uint8_t prev_reply);
void __fastcall__ kff_write_reply(uint8_t reply);
uint8_t __fastcall__ kff_read_byte(void);
void __fastcall__ kff_write_byte(uint8_t byte);
uint8_t __fastcall__ c64_getin(void);
void __fastcall__ c64_chrout(uint8_t ch);

#endif
