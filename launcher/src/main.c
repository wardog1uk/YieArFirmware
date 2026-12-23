/* Yie Ar Firmware Milestone 2 C64 Launcher: SD File Browser, Bidirectional .UPD Updater & HW Info */

#include "types.h"

#define SCREEN_RAM   ((volatile uint8_t *)0x0400)
#define COLOR_RAM    ((volatile uint8_t *)0xD800)
#define VIC_BORDER   (*(volatile uint8_t *)0xD020)
#define VIC_BG       (*(volatile uint8_t *)0xD021)

#define COL_BLACK    0
#define COL_WHITE    1
#define COL_RED      2
#define COL_CYAN     3
#define COL_GREEN    5
#define COL_BLUE     6
#define COL_YELLOW   7
#define COL_LTRED    10
#define COL_DKGREY   11
#define COL_GREY     12
#define COL_LTGREEN  13
#define COL_LTBLUE   14
#define COL_LTGREY   15

#define KEY_UP       0x91
#define KEY_DOWN     0x11
#define KEY_LEFT     0x9D
#define KEY_RIGHT    0x1D
#define KEY_RETURN   0x0D
#define KEY_DEL      0x14
#define KEY_STOP     0x03

static const uint16_t row_offsets[25] = {
    0, 40, 80, 120, 160, 200, 240, 280, 320, 360,
    400, 440, 480, 520, 560, 600, 640, 680, 720, 760,
    800, 840, 880, 920, 960
};

static const char hex_digits[] = "0123456789ABCDEF";
static uint8_t path_buf[PATH_DISPLAY_WIDTH];
static uint8_t row_buf[ROW_WIDTH];
static uint8_t msg_buf[MAX_BANNER_LEN];
static uint8_t status_buf[STATUS_PACKET_SIZE];
static uint8_t upd_name_buf[FW_NAME_SIZE];

uint8_t __fastcall__ c64_petscii_to_scr(uint8_t c)
{
    /* Convert cc65 -t c64 PETSCII string literal byte to C64 mixed-case screen code */
    if (c >= 0xC1 && c <= 0xDA) {
        return (uint8_t)(c - 0x80); /* Uppercase A..Z -> 0x41..0x5A */
    }
    if (c >= 0x41 && c <= 0x5A) {
        return (uint8_t)(c - 0x40); /* Lowercase a..z -> 0x01..0x1A */
    }
    if (c == 0x40) return 0x00;
    if (c == 0x5B) return 0x1B;
    if (c == 0x5D) return 0x1D;
    if (c == 0xA4) return 0x64;
    return c;
}

static void clear_screen(uint8_t color)
{
    uint16_t i;
    VIC_BORDER = COL_BLACK;
    VIC_BG = COL_BLACK;
    for (i = 0; i < 1000; ++i) {
        SCREEN_RAM[i] = 0x20;
        COLOR_RAM[i] = color;
    }
}

static void put_str_at(uint8_t row, uint8_t col, const char *s, uint8_t color, uint8_t rev)
{
    uint16_t pos = row_offsets[row] + col;
    while (*s) {
        uint8_t sc = c64_petscii_to_scr((uint8_t)*s++);
        if (rev) {
            sc |= 0x80;
        }
        SCREEN_RAM[pos] = sc;
        COLOR_RAM[pos] = color;
        pos++;
    }
}

static void put_raw_scr(uint8_t row, uint8_t col, const uint8_t *buf, uint8_t len, uint8_t color, uint8_t rev)
{
    uint16_t pos = row_offsets[row] + col;
    uint8_t i;
    for (i = 0; i < len; ++i) {
        uint8_t sc = buf[i];
        if (rev) {
            sc |= 0x80;
        }
        SCREEN_RAM[pos + i] = sc;
        COLOR_RAM[pos + i] = color;
    }
}

static void draw_hline(uint8_t row, uint8_t color)
{
    uint16_t pos = row_offsets[row];
    uint8_t i;
    for (i = 0; i < 40; ++i) {
        SCREEN_RAM[pos + i] = 0x40; /* Horizontal line in C64 charset */
        COLOR_RAM[pos + i] = color;
    }
}

static void draw_topbar(const char *subtitle, uint8_t flags, uint8_t has_flags)
{
    uint8_t i;
    for (i = 0; i < 40; ++i) {
        SCREEN_RAM[i] = 0xA0; /* Reversed space */
        COLOR_RAM[i] = COL_CYAN;
    }
    put_str_at(0, 1, "Yie Ar Firmware v" FW_VERSION_STR, COL_CYAN, 1);
    if (has_flags) {
        put_str_at(0, 24, (flags & DIR_FLAG_IS_NTSC) ? "[NTSC]" : "[PAL ]", COL_CYAN, 1);
        put_str_at(0, 31, (flags & DIR_FLAG_IS_FAT32) ? "[FAT32]" : "[FAT16]", COL_CYAN, 1);
    } else {
        put_str_at(0, 24, subtitle, COL_CYAN, 1);
    }
}

static void set_row_highlight(uint8_t idx, uint8_t on)
{
    uint16_t pos = row_offsets[3 + idx] + 1;
    uint8_t i;
    uint8_t col = on ? COL_WHITE : COL_LTGREY;
    for (i = 0; i < ROW_WIDTH; ++i) {
        uint8_t sc = SCREEN_RAM[pos + i];
        SCREEN_RAM[pos + i] = on ? (uint8_t)(sc | 0x80) : (uint8_t)(sc & 0x7F);
        COLOR_RAM[pos + i] = col;
    }
}

static uint8_t wait_any_key(void)
{
    uint8_t k;
    do {
        k = c64_getin();
    } while (k == 0);
    return k;
}

static void show_banner(uint8_t is_warning)
{
    uint8_t len = kff_read_byte();
    uint8_t i;
    uint8_t row = 8;
    uint8_t col = 1;
    uint8_t color = is_warning ? COL_YELLOW : COL_LTGREEN;

    if (len > MAX_BANNER_LEN) {
        len = MAX_BANNER_LEN;
    }
    for (i = 0; i < len; ++i) {
        msg_buf[i] = kff_read_byte();
    }

    clear_screen(COL_WHITE);
    draw_topbar(is_warning ? "WARNING" : "STATUS", 0, 0);
    draw_hline(6, is_warning ? COL_LTRED : COL_CYAN);
    draw_hline(13, is_warning ? COL_LTRED : COL_CYAN);

    for (i = 0; i < len; ++i) {
        SCREEN_RAM[row_offsets[row] + col] = msg_buf[i];
        COLOR_RAM[row_offsets[row] + col] = color;
        col++;
        if (col >= 39) {
            col = 1;
            row++;
        }
    }

    if (is_warning) {
        put_str_at(15, 8, "Press any key to continue", COL_WHITE, 0);
        wait_any_key();
    }
}

static uint8_t show_upd_confirm(void)
{
    uint8_t name_len = kff_read_byte();
    uint8_t i;
    uint8_t k;

    for (i = 0; i < FW_NAME_SIZE; ++i) {
        upd_name_buf[i] = kff_read_byte();
    }
    if (name_len > FW_NAME_SIZE) {
        name_len = FW_NAME_SIZE;
    }

    clear_screen(COL_WHITE);
    draw_topbar("FIRMWARE UPDATE", 0, 0);
    draw_hline(3, COL_LTRED);
    put_str_at(5, 2, "Flash validated 64 KB .UPD image?", COL_WHITE, 0);
    put_str_at(7, 2, "Target: ", COL_CYAN, 0);
    put_raw_scr(7, 10, upd_name_buf, name_len, COL_YELLOW, 0);

    put_str_at(10, 2, "WARNING: DO NOT POWER OFF OR RESET", COL_LTRED, 0);
    put_str_at(11, 2, "DURING FLASH SECTORS 0-3!", COL_LTRED, 0);
    put_str_at(13, 2, "Power-loss recovery: BOOT0 DFU/SWD", COL_GREY, 0);
    draw_hline(15, COL_LTRED);

    put_str_at(17, 2, "[Y] Flash Firmware    [N] Cancel", COL_LTGREEN, 0);

    for (;;) {
        k = wait_any_key();
        if (k == 'y' || k == 'Y') {
            return REPLY_CONFIRM_OK;
        }
        if (k == 'n' || k == 'N' || k == KEY_STOP) {
            return REPLY_CANCEL;
        }
    }
}

static void show_upd_flashing(void)
{
    clear_screen(COL_WHITE);
    VIC_BORDER = COL_RED;
    draw_topbar("FLASHING...", 0, 0);
    put_str_at(9, 4, "ERASING & PROGRAMMING SECTORS 0-3", COL_YELLOW, 0);
    put_str_at(11, 6, "DO NOT POWER OFF OR RESET!", COL_LTRED, 0);
    put_str_at(14, 5, "C64 will reboot automatically...", COL_WHITE, 0);
}

static void put_hex8(uint8_t row, uint8_t col, uint8_t v, uint8_t color)
{
    char tmp[4];
    tmp[0] = '$';
    tmp[1] = hex_digits[v >> 4];
    tmp[2] = hex_digits[v & 0x0F];
    tmp[3] = 0;
    put_str_at(row, col, tmp, color, 0);
}

static void put_hex16(uint8_t row, uint8_t col, uint16_t v, uint8_t color)
{
    char tmp[6];
    tmp[0] = '$';
    tmp[1] = hex_digits[(v >> 12) & 0x0F];
    tmp[2] = hex_digits[(v >> 8) & 0x0F];
    tmp[3] = hex_digits[(v >> 4) & 0x0F];
    tmp[4] = hex_digits[v & 0x0F];
    tmp[5] = 0;
    put_str_at(row, col, tmp, color, 0);
}

static uint8_t handle_status_screen(void)
{
    uint8_t i;
    uint8_t key;
    uint8_t tx_byte = 0x10;
    uint8_t expected_echo = 0x00;
    uint8_t has_pinged = 0;
    uint8_t id_val = kff_read_id();
    uint8_t ram_ok = (kff_ram_test(0x5A) == 0x5A) && (kff_ram_test(0xA5) == 0xA5);

    for (;;) {
        uint16_t phi2_ticks;
        uint16_t ping_count;
        uint8_t last_echo;

        for (i = 0; i < STATUS_PACKET_SIZE; ++i) {
            status_buf[i] = kff_read_byte();
        }
        phi2_ticks = (uint16_t)status_buf[1] | ((uint16_t)status_buf[2] << 8);
        ping_count = (uint16_t)status_buf[4] | ((uint16_t)status_buf[5] << 8);
        last_echo = status_buf[6];

        clear_screen(COL_WHITE);
        draw_topbar("HW DIAGNOSTICS", 0, 0);

        put_str_at(3, 2, "KFF ID ($DE09) :", COL_WHITE, 0);
        put_hex8(3, 19, id_val, (id_val == KFF_ID_VALUE) ? COL_LTGREEN : COL_LTRED);

        put_str_at(5, 2, "IO1 RAM ($DE03):", COL_WHITE, 0);
        put_str_at(5, 19, ram_ok ? "OK" : "FAIL", ram_ok ? COL_LTGREEN : COL_LTRED, 0);

        put_str_at(7, 2, "VIDEO STANDARD :", COL_WHITE, 0);
        put_str_at(7, 19, status_buf[0] ? "NTSC" : "PAL", COL_YELLOW, 0);

        put_str_at(9, 2, "PHI2 PERIOD    :", COL_WHITE, 0);
        put_hex16(9, 19, phi2_ticks, COL_YELLOW);

        put_str_at(11, 2, "PING COUNT     :", COL_WHITE, 0);
        put_hex16(11, 19, ping_count, COL_YELLOW);

        put_str_at(13, 2, "ECHO VERIFY    :", COL_WHITE, 0);
        put_hex8(13, 19, last_echo, COL_WHITE);
        if (!has_pinged) {
            put_str_at(13, 24, "(IDLE)", COL_GREY, 0);
        } else if (last_echo == expected_echo) {
            put_str_at(13, 24, "MATCH", COL_LTGREEN, 0);
        } else {
            put_str_at(13, 24, "MISMATCH", COL_LTRED, 0);
        }

        put_str_at(17, 2, "[SPACE] Ping STM32   [B] Back", COL_CYAN, 0);
        put_str_at(19, 2, "[R] Reset", COL_CYAN, 0);

        for (;;) {
            key = wait_any_key();
            if (key == ' ') {
                tx_byte++;
                expected_echo = tx_byte ^ 0x5A;
                has_pinged = 1;
                kff_write_byte(tx_byte);
                kff_write_reply(REPLY_PING);
                while (kff_wait_cmd(REPLY_PING) != CMD_STATUS) {}
                break;
            } else if (key == 'r' || key == 'R') {
                return REPLY_RESET;
            } else if (key == 'b' || key == 'B' || key == KEY_STOP) {
                return REPLY_CANCEL;
            }
        }
    }
}

static uint8_t handle_dir_page(void)
{
    uint8_t flags = kff_read_byte();
    uint8_t count = kff_read_byte();
    uint8_t selected = kff_read_byte();
    uint8_t page_no = kff_read_byte();
    uint8_t i, j, key;

    if (count > PAGE_ENTRIES) {
        count = PAGE_ENTRIES;
    }
    for (i = 0; i < PATH_DISPLAY_WIDTH; ++i) {
        path_buf[i] = kff_read_byte();
    }

    clear_screen(COL_LTGREY);
    draw_topbar("", flags, 1);

    put_str_at(1, 1, "Dir: ", COL_YELLOW, 0);
    put_raw_scr(1, 6, path_buf, PATH_DISPLAY_WIDTH, COL_WHITE, 0);
    draw_hline(2, COL_DKGREY);

    if (count == 0) {
        put_str_at(4, 2, "(empty directory)", COL_GREY, 0);
    } else {
        for (i = 0; i < count; ++i) {
            for (j = 0; j < ROW_WIDTH; ++j) {
                row_buf[j] = kff_read_byte();
            }
            put_raw_scr((uint8_t)(3 + i), 1, row_buf, ROW_WIDTH, COL_LTGREY, 0);
        }
        if (selected >= count) {
            selected = 0;
        }
        set_row_highlight(selected, 1);
    }

    draw_hline(19, COL_DKGREY);
    put_str_at(20, 1, "[CRSR] Move/Page  [RET] Open/Flash", COL_CYAN, 0);
    put_str_at(21, 1, "[DEL]  Up Dir     [I]   HW Info", COL_CYAN, 0);
    put_str_at(22, 1, "[R]    Reset      Page:", COL_CYAN, 0);
    put_hex8(22, 25, (uint8_t)(page_no + 1), COL_YELLOW);
    if (flags & DIR_FLAG_HAS_PREV) {
        put_str_at(22, 30, "<", COL_LTGREEN, 0);
    }
    if (flags & DIR_FLAG_HAS_NEXT) {
        put_str_at(22, 32, ">", COL_LTGREEN, 0);
    }

    for (;;) {
        key = wait_any_key();
        if (key == KEY_DOWN && count > 0) {
            set_row_highlight(selected, 0);
            if (selected + 1 < count) {
                selected++;
            } else {
                selected = 0;
            }
            set_row_highlight(selected, 1);
        } else if (key == KEY_UP && count > 0) {
            set_row_highlight(selected, 0);
            if (selected > 0) {
                selected--;
            } else {
                selected = (uint8_t)(count - 1);
            }
            set_row_highlight(selected, 1);
        } else if (key == KEY_RIGHT && (flags & DIR_FLAG_HAS_NEXT)) {
            return REPLY_DIR_NEXT;
        } else if (key == KEY_LEFT && (flags & DIR_FLAG_HAS_PREV)) {
            return REPLY_DIR_PREV;
        } else if (key == KEY_DEL && (flags & DIR_FLAG_IN_SUBDIR)) {
            return REPLY_DIR_UP;
        } else if (key == KEY_RETURN && count > 0) {
            kff_write_byte(selected);
            return REPLY_SELECT;
        } else if (key == 'i' || key == 'I') {
            return REPLY_STATUS;
        } else if (key == 'r' || key == 'R') {
            return REPLY_RESET;
        }
    }
}

static uint8_t handle_txt_page(void)
{
    uint8_t flags = kff_read_byte();
    uint8_t count = kff_read_byte();
    uint8_t page_lo = kff_read_byte();
    uint8_t page_hi = kff_read_byte();
    uint16_t disp_page = (uint16_t)((uint16_t)page_lo | ((uint16_t)page_hi << 8)) + 1;
    uint8_t i, j, key, arrow_col;

    if (count > TXT_PAGE_ROWS) {
        count = TXT_PAGE_ROWS;
    }
    for (i = 0; i < PATH_DISPLAY_WIDTH; ++i) {
        path_buf[i] = kff_read_byte();
    }

    clear_screen(COL_WHITE);
    draw_topbar("TEXT VIEWER", 0, 0);

    put_str_at(1, 1, "File: ", COL_YELLOW, 0);
    put_raw_scr(1, 7, path_buf, PATH_DISPLAY_WIDTH, COL_WHITE, 0);
    draw_hline(2, COL_DKGREY);

    if (count == 0) {
        put_str_at(4, 2, "(empty file)", COL_GREY, 0);
    } else {
        for (i = 0; i < count; ++i) {
            for (j = 0; j < ROW_WIDTH; ++j) {
                row_buf[j] = kff_read_byte();
            }
            put_raw_scr((uint8_t)(3 + i), 1, row_buf, ROW_WIDTH, COL_WHITE, 0);
        }
    }

    draw_hline(21, COL_DKGREY);
    put_str_at(22, 1, "[CRSR/SPC] Page    [B/DEL] Back", COL_CYAN, 0);
    put_str_at(23, 1, "[R] Reset          Page:", COL_CYAN, 0);
    if (disp_page < 256) {
        put_hex8(23, 26, (uint8_t)disp_page, COL_YELLOW);
        arrow_col = 31;
    } else {
        put_hex16(23, 26, disp_page, COL_YELLOW);
        arrow_col = 33;
    }
    if (flags & DIR_FLAG_HAS_PREV) {
        put_str_at(23, arrow_col, "<", COL_LTGREEN, 0);
    }
    if (flags & DIR_FLAG_HAS_NEXT) {
        put_str_at(23, (uint8_t)(arrow_col + 2), ">", COL_LTGREEN, 0);
    }

    for (;;) {
        key = wait_any_key();
        if ((key == KEY_RIGHT || key == KEY_DOWN || key == ' ') && (flags & DIR_FLAG_HAS_NEXT)) {
            return REPLY_DIR_NEXT;
        } else if ((key == KEY_LEFT || key == KEY_UP) && (flags & DIR_FLAG_HAS_PREV)) {
            return REPLY_DIR_PREV;
        } else if (key == 'b' || key == 'B' || key == KEY_DEL || key == KEY_STOP) {
            return REPLY_CANCEL;
        } else if (key == 'r' || key == 'R') {
            return REPLY_RESET;
        }
    }
}

void main(void)
{
    uint8_t cmd;
    uint8_t last_reply = CMD_NONE;

    clear_screen(COL_WHITE);
    draw_topbar("BOOTING...", 0, 0);
    put_str_at(8, 8, "Syncing with STM32...", COL_YELLOW, 0);

    /* 1. Initial handshake with STM32 */
    do {
        cmd = kff_wait_cmd(last_reply);
    } while (cmd != CMD_SYNC);
    last_reply = REPLY_OK;
    kff_write_reply(last_reply);

    /* 2. Main command dispatch loop */
    for (;;) {
        cmd = kff_wait_cmd(last_reply);
        if (cmd == CMD_MESSAGE) {
            show_banner(0);
            last_reply = REPLY_OK;
        } else if (cmd == CMD_WARNING) {
            show_banner(1);
            last_reply = REPLY_OK;
        } else if (cmd == CMD_DIR_PAGE) {
            last_reply = handle_dir_page();
        } else if (cmd == CMD_UPD_CONFIRM) {
            last_reply = show_upd_confirm();
        } else if (cmd == CMD_UPD_FLASHING) {
            show_upd_flashing();
            kff_write_reply(REPLY_OK);
            for (;;) {} /* Park cleanly while STM32 erases/flashes and resets */
        } else if (cmd == CMD_STATUS) {
            last_reply = handle_status_screen();
        } else if (cmd == CMD_TXT_PAGE) {
            last_reply = handle_txt_page();
        } else {
            last_reply = REPLY_OK;
        }
        kff_write_reply(last_reply);
        if (last_reply == REPLY_RESET) {
            for (;;) {}
        }
    }
}
