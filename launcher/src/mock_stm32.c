/*
 * Mock STM32 + Virtual SD backend for standalone PRG launcher testing.
 *
 * Linked ONLY into yiearfirmware_launcher.prg (the 16 KB cartridge ROM links
 * src/comm.s for real $DE00..$DE09 hardware I/O). Implements the exact same
 * kff_* mailbox API and protocol state machine as firmware/src/main.rs so the
 * unmodified launcher UI (main.o) can be exercised interactively in VICE or
 * on a C64 without a Kung Fu Flash cartridge attached.
 */

#include "types.h"

extern void prg_soft_reset(void);

#define KERNAL_PALNTS (*(volatile uint8_t *)0x02A6)
#define VIC_RASTER (*(volatile uint8_t *)0xD012)
#define VIC_BORDER (*(volatile uint8_t *)0xD020)
#define SCREEN_RAM ((volatile uint8_t *)0x0400)
#define COLOR_RAM ((volatile uint8_t *)0xD800)

#define TX_BUF_SIZE 800
#define RX_BUF_SIZE 8
#define MAX_DIR_DEPTH 4

#define STATE_BOOT_SYNC 0
#define STATE_BOOT_BANNER 1
#define STATE_DIR_PAGE 2
#define STATE_WARNING 3
#define STATE_UPD_CONFIRM 4
#define STATE_UPD_FLASHING 5
#define STATE_STATUS 6
#define STATE_TXT_PAGE 7

#define KIND_DIR 0
#define KIND_UPD_OK 1
#define KIND_UPD_PAL_ONLY 2
#define KIND_UPD_BAD_SIZE 3
#define KIND_UPD_NO_MARKER 4
#define KIND_PRG 5
#define KIND_P00 6
#define KIND_CRT 7
#define KIND_D64 8
#define KIND_T64 9
#define KIND_TXT 10
#define KIND_OTHER 11

#define DIR_ROOT 0
#define DIR_FIRMWARE 1
#define DIR_GAMES 2
#define DIR_CLASSIC 3
#define DIR_DEMOS 4
#define DIR_EMPTY 5

/* 4-byte power-of-2 entry struct so cc65 avoids multiply helpers. */
typedef struct
{
    const char *name;
    uint8_t kind;
    uint8_t arg; /* subdir ID for KIND_DIR, target name ID for UPD */
} MockEntry;

static const char *const upd_targets[] = {
    "Kung Fu Flash/YieAr",
    "Kung Fu Flash v1.50",
    "Kung Fu Flash v1.1 "};

static const char *const txt_titles[] = {
    "README.txt",
    "CHANGELOG.txt",
    "NOTES.txt"};

static const char *const txt_contents[] = {
    "Yie Ar Firmware - Text File Viewer\n"
    "==================================\n"
    "\n"
    "Welcome to the standalone PRG test\n"
    "build of the C64 Launcher!\n"
    "\n"
    "This mock README demonstrates line\n"
    "wrapping across long paragraphs: lines longer than 38 characters wrap cleanly onto the next row without losing characters.\n"
    "\n"
    "Controls:\n"
    "  CRSR DOWN/RIGHT or SPACE : Next page\n"
    "  CRSR UP/LEFT             : Prev page\n"
    "  B, DEL, or RUN/STOP      : Back\n"
    "  R                        : Reset\n"
    "\n"
    "--- Page 2 begins below ---\n"
    "\n"
    "Milestone 3 Section 1 adds zero-alloc\n"
    "FAT16/FAT32 streaming text playback.\n"
    "\n"
    "Files of any size can be read directly\n"
    "from MicroSD without copying the whole\n"
    "file into the 64 KB DAT_BUFFER.\n"
    "\n"
    "End of README.txt.",

    "Yie Ar Firmware Changelog\n"
    "-------------------------\n"
    "\n"
    "v0.2 - Milestone 2:\n"
    "  * 4-bit SDIO @ 12 MHz\n"
    "  * FAT16/FAT32 + VFAT LFN browser\n"
    "  * Bidirectional .UPD updater\n"
    "\n"
    "Milestone 3 (in progress):\n"
    "  * Section 1: .TXT file viewer",

    ""};

static const char *const dir_path_names[] = {
    "",
    "FIRMWARE",
    "GAMES",
    "CLASSIC",
    "DEMOS",
    "EMPTY"};

static const char *const kind_badges[] = {
    "DIR", /* KIND_DIR */
    "UPD", /* KIND_UPD_OK */
    "UPD", /* KIND_UPD_PAL_ONLY */
    "UPD", /* KIND_UPD_BAD_SIZE */
    "UPD", /* KIND_UPD_NO_MARKER */
    "PRG", /* KIND_PRG */
    "P00", /* KIND_P00 */
    "CRT", /* KIND_CRT */
    "D64", /* KIND_D64 */
    "T64", /* KIND_T64 */
    "TXT", /* KIND_TXT */
    "   "  /* KIND_OTHER */
};

static const MockEntry root_entries[] = {
    {"FIRMWARE", KIND_DIR, DIR_FIRMWARE},
    {"GAMES", KIND_DIR, DIR_GAMES},
    {"DEMOS", KIND_DIR, DIR_DEMOS},
    {"EMPTY", KIND_DIR, DIR_EMPTY},
    {"YieArFirmware_v" FW_VERSION_STR ".upd", KIND_UPD_OK, 0},
    {"KungFuFlash_v1.50.upd", KIND_UPD_OK, 1},
    {"Yie_Ar_Kung-Fu.prg", KIND_PRG, 0},
    {"Final_Cartridge_III.crt", KIND_CRT, 0},
    {"Ultima_IV_Disk1.d64", KIND_D64, 0},
    {"Impossible_Mission.t64", KIND_T64, 0},
    {"Turrican_II.p00", KIND_P00, 0},
    {"README.txt", KIND_TXT, 0},
    {"Long_Filename_Truncation_Test_12345.prg", KIND_PRG, 0},
    {"RAW_DATA.bin", KIND_OTHER, 0},
    {"Boulder_Dash.prg", KIND_PRG, 0},
    {"EasyFlash_Menu.crt", KIND_CRT, 0},
    /* Page 2 */
    {"Elite_1985.d64", KIND_D64, 0},
    {"Wizball.t64", KIND_T64, 0},
    {"CHANGELOG.txt", KIND_TXT, 1}};

static const MockEntry firmware_entries[] = {
    {"YieArFirmware_v" FW_VERSION_STR ".upd", KIND_UPD_OK, 0},
    {"KungFuFlash_v1.50.upd", KIND_UPD_OK, 1},
    {"KFF_v1.1_PALOnly.upd", KIND_UPD_PAL_ONLY, 2},
    {"BadSize_Corrupt.upd", KIND_UPD_BAD_SIZE, 0},
    {"MissingMarker.upd", KIND_UPD_NO_MARKER, 0}};

static const MockEntry games_entries[] = {
    {"CLASSIC", KIND_DIR, DIR_CLASSIC},
    {"Archon.prg", KIND_PRG, 0},
    {"Armalyte.crt", KIND_CRT, 0},
    {"Bruce_Lee.prg", KIND_PRG, 0},
    {"California_Games.d64", KIND_D64, 0},
    {"Delta.t64", KIND_T64, 0},
    {"Giana_Sisters.prg", KIND_PRG, 0},
    {"IK_Plus.p00", KIND_P00, 0},
    {"Jumpman.prg", KIND_PRG, 0},
    {"Katakis.d64", KIND_D64, 0},
    {"Last_Ninja_2.d64", KIND_D64, 0},
    {"Lode_Runner.prg", KIND_PRG, 0},
    {"Maniac_Mansion.d64", KIND_D64, 0},
    {"Montezuma.t64", KIND_T64, 0},
    {"Nebulus.prg", KIND_PRG, 0},
    /* Page 2 (15 FAT items + ".." fill Page 1) */
    {"Paradroid.prg", KIND_PRG, 0},
    {"Uridium.crt", KIND_CRT, 0}};

static const MockEntry classic_entries[] = {
    {"Yie_Ar_Kung-Fu.prg", KIND_PRG, 0},
    {"Commando.crt", KIND_CRT, 0},
    {"Bubble_Bobble.d64", KIND_D64, 0}};

static const MockEntry demos_entries[] = {
    {"Edge_of_Disgrace.d64", KIND_D64, 0},
    {"Deus_Ex_Machina.prg", KIND_PRG, 0},
    {"NOTES.txt", KIND_TXT, 2}};

static const MockEntry *const dir_tables[] = {
    root_entries,
    firmware_entries,
    games_entries,
    classic_entries,
    demos_entries,
    (const MockEntry *)0};

static const uint8_t dir_counts[] = {
    (uint8_t)(sizeof(root_entries) / sizeof(root_entries[0])),
    (uint8_t)(sizeof(firmware_entries) / sizeof(firmware_entries[0])),
    (uint8_t)(sizeof(games_entries) / sizeof(games_entries[0])),
    (uint8_t)(sizeof(classic_entries) / sizeof(classic_entries[0])),
    (uint8_t)(sizeof(demos_entries) / sizeof(demos_entries[0])),
    0};

static uint8_t tx_buf[TX_BUF_SIZE];
static uint16_t tx_pos;
static uint16_t tx_len;

static uint8_t rx_buf[RX_BUF_SIZE];
static uint8_t rx_pos;

static uint8_t initialized;
static uint8_t is_ntsc;
static uint8_t ram_scratch;
static uint8_t mock_state;
static uint8_t mock_cmd;

static uint8_t dir_stack[MAX_DIR_DEPTH + 1];
static uint8_t dir_depth;
static uint8_t cur_page;
static uint8_t cur_selected;
static uint8_t cur_has_more;

static uint16_t ping_count;
static uint8_t last_echo;
static uint8_t mock_last_reply;
static uint8_t cur_txt_id;
static uint16_t cur_txt_page;
static uint8_t cur_txt_has_more;
static uint8_t txt_line_buf[ROW_WIDTH];

static void tx_reset(void)
{
    tx_pos = 0;
    tx_len = 0;
}

static void tx_put(uint8_t b)
{
    if (tx_len < TX_BUF_SIZE)
    {
        tx_buf[tx_len] = b;
        tx_len++;
    }
}

static void wait_frames_or_key(uint8_t frames)
{
    while (frames > 0)
    {
        while (VIC_RASTER != 0xFF)
        {
            if (c64_getin() != 0)
            {
                return;
            }
        }
        while (VIC_RASTER == 0xFF)
        {
            if (c64_getin() != 0)
            {
                return;
            }
        }
        frames--;
    }
}

static void queue_banner(uint8_t cmd_code, uint8_t next_state, const char *msg)
{
    uint8_t len = 0;
    const char *p = msg;

    while (*p && len < MAX_BANNER_LEN)
    {
        len++;
        p++;
    }

    tx_reset();
    tx_put(len);
    p = msg;
    while (len > 0)
    {
        tx_put(c64_petscii_to_scr((uint8_t)*p++));
        len--;
    }

    mock_state = next_state;
    mock_cmd = cmd_code;
}

static void queue_upd_confirm(uint8_t target_idx)
{
    const char *name = upd_targets[target_idx];
    uint8_t len = 0;
    uint8_t i;
    const char *p = name;

    while (*p && len < FW_NAME_SIZE)
    {
        len++;
        p++;
    }

    tx_reset();
    tx_put(len);
    for (i = 0; i < FW_NAME_SIZE; ++i)
    {
        if (i < len)
        {
            tx_put(c64_petscii_to_scr((uint8_t)name[i]));
        }
        else
        {
            tx_put(0x20);
        }
    }

    mock_state = STATE_UPD_CONFIRM;
    mock_cmd = CMD_UPD_CONFIRM;
}

static void queue_status_packet(void)
{
    uint16_t phi2 = is_ntsc ? 163 : 167;

    tx_reset();
    tx_put(is_ntsc);
    tx_put((uint8_t)(phi2 & 0xFF));
    tx_put((uint8_t)(phi2 >> 8));
    tx_put(0); /* phi2_offset */
    tx_put((uint8_t)(ping_count & 0xFF));
    tx_put((uint8_t)(ping_count >> 8));
    tx_put(last_echo);
    tx_put(FW_VERSION_BYTE);

    mock_state = STATE_STATUS;
    mock_cmd = CMD_STATUS;
}

static void emit_dir_row(const char *name, const char *badge)
{
    uint8_t i;
    const char *p = name;

    for (i = 0; i < 34; ++i)
    {
        if (*p)
        {
            tx_put(c64_petscii_to_scr((uint8_t)*p++));
        }
        else
        {
            tx_put(0x20);
        }
    }
    tx_put(0x20);
    tx_put(c64_petscii_to_scr((uint8_t)badge[0]));
    tx_put(c64_petscii_to_scr((uint8_t)badge[1]));
    tx_put(c64_petscii_to_scr((uint8_t)badge[2]));
}

static void emit_path_display(void)
{
    uint8_t out_len = 0;
    uint8_t d;

    tx_put(c64_petscii_to_scr('/'));
    out_len++;

    for (d = 1; d <= dir_depth; ++d)
    {
        const char *seg = dir_path_names[dir_stack[d]];
        uint8_t seg_len = 0;
        const char *p = seg;

        while (*p)
        {
            seg_len++;
            p++;
        }
        if ((uint8_t)(out_len + seg_len + 1) >= PATH_DISPLAY_WIDTH)
        {
            break;
        }
        p = seg;
        while (*p)
        {
            tx_put(c64_petscii_to_scr((uint8_t)*p++));
            out_len++;
        }
        tx_put(c64_petscii_to_scr('/'));
        out_len++;
    }

    while (out_len < PATH_DISPLAY_WIDTH)
    {
        tx_put(0x20);
        out_len++;
    }
}

static uint8_t compute_fat_skip(uint8_t in_subdir, uint8_t page)
{
    uint8_t skip = 0;
    uint8_t p = page;

    if (!in_subdir)
    {
        while (p > 0)
        {
            skip = (uint8_t)(skip + PAGE_ENTRIES);
            p--;
        }
        return skip;
    }
    if (page == 0)
    {
        return 0;
    }
    skip = (uint8_t)(PAGE_ENTRIES - 1);
    p--;
    while (p > 0)
    {
        skip = (uint8_t)(skip + PAGE_ENTRIES);
        p--;
    }
    return skip;
}

static void queue_dir_page(void)
{
    uint8_t dir_id = dir_stack[dir_depth];
    uint8_t in_subdir = (dir_depth > 0) ? 1 : 0;
    uint8_t row0_parent = (in_subdir && cur_page == 0) ? 1 : 0;
    uint8_t fat_skip = compute_fat_skip(in_subdir, cur_page);
    uint8_t fat_cap = row0_parent ? (uint8_t)(PAGE_ENTRIES - 1) : (uint8_t)PAGE_ENTRIES;
    uint8_t dir_total = dir_counts[dir_id];
    uint8_t fat_count = 0;
    uint8_t total_rows;
    uint8_t flags = DIR_FLAG_IS_FAT32;
    uint8_t i;
    const MockEntry *entries = dir_tables[dir_id];

    if (dir_total > fat_skip)
    {
        fat_count = (uint8_t)(dir_total - fat_skip);
        if (fat_count > fat_cap)
        {
            fat_count = fat_cap;
        }
    }
    cur_has_more = ((uint8_t)(fat_skip + fat_count) < dir_total) ? 1 : 0;

    total_rows = (uint8_t)(row0_parent + fat_count);
    if (total_rows == 0)
    {
        cur_selected = 0;
    }
    else if (cur_selected >= total_rows)
    {
        cur_selected = (uint8_t)(total_rows - 1);
    }

    if (cur_page > 0)
    {
        flags |= DIR_FLAG_HAS_PREV;
    }
    if (cur_has_more)
    {
        flags |= DIR_FLAG_HAS_NEXT;
    }
    if (in_subdir)
    {
        flags |= DIR_FLAG_IN_SUBDIR;
    }
    if (is_ntsc)
    {
        flags |= DIR_FLAG_IS_NTSC;
    }

    tx_reset();
    tx_put(flags);
    tx_put(total_rows);
    tx_put(cur_selected);
    tx_put(cur_page);
    emit_path_display();

    if (row0_parent)
    {
        emit_dir_row("..", "DIR");
    }

    if (entries != (const MockEntry *)0)
    {
        const MockEntry *e = entries;
        for (i = 0; i < fat_skip; ++i)
        {
            ++e;
        }
        for (i = 0; i < fat_count; ++i)
        {
            emit_dir_row(e->name, kind_badges[e->kind]);
            ++e;
        }
    }

    mock_state = STATE_DIR_PAGE;
    mock_cmd = CMD_DIR_PAGE;
}

static void queue_txt_page(void)
{
    const char *src = txt_contents[cur_txt_id];
    const char *title = txt_titles[cur_txt_id];
    uint16_t skip = 0;
    uint16_t p_cnt = cur_txt_page;
    uint16_t lines_seen = 0;
    uint8_t row_count = 0;
    uint8_t has_more = 0;
    uint8_t col = 0;
    uint8_t line_has_content = 0;
    uint8_t flags = DIR_FLAG_IS_FAT32;
    uint8_t i;
    const char *p = title;

    while (p_cnt > 0)
    {
        skip = (uint16_t)(skip + TXT_PAGE_ROWS);
        p_cnt--;
    }

    for (i = 0; i < ROW_WIDTH; ++i)
    {
        txt_line_buf[i] = 0x20;
    }

    /* Reserve 4-byte header + 32-byte title at start of tx_buf, fill rows, then patch header */
    tx_reset();
    tx_put(0);
    tx_put(0);
    tx_put((uint8_t)(cur_txt_page & 0xFF));
    tx_put((uint8_t)(cur_txt_page >> 8));
    for (i = 0; i < PATH_DISPLAY_WIDTH; ++i)
    {
        if (*p)
        {
            tx_put(c64_petscii_to_scr((uint8_t)*p++));
        }
        else
        {
            tx_put(0x20);
        }
    }

    while (*src)
    {
        uint8_t ch = (uint8_t)*src++;
        if (ch == '\n')
        {
            if (lines_seen < skip)
            {
                lines_seen++;
            }
            else if (row_count < TXT_PAGE_ROWS)
            {
                for (i = 0; i < ROW_WIDTH; ++i)
                {
                    tx_put(txt_line_buf[i]);
                }
                row_count++;
                lines_seen++;
            }
            else
            {
                has_more = 1;
                break;
            }
            for (i = 0; i < ROW_WIDTH; ++i)
            {
                txt_line_buf[i] = 0x20;
            }
            col = 0;
            line_has_content = 0;
            continue;
        }

        if (row_count >= TXT_PAGE_ROWS)
        {
            has_more = 1;
            break;
        }
        if (col >= ROW_WIDTH)
        {
            if (lines_seen < skip)
            {
                lines_seen++;
            }
            else if (row_count < TXT_PAGE_ROWS)
            {
                for (i = 0; i < ROW_WIDTH; ++i)
                {
                    tx_put(txt_line_buf[i]);
                }
                row_count++;
                lines_seen++;
            }
            if (row_count >= TXT_PAGE_ROWS)
            {
                has_more = 1;
                break;
            }
            for (i = 0; i < ROW_WIDTH; ++i)
            {
                txt_line_buf[i] = 0x20;
            }
            col = 0;
        }
        txt_line_buf[col++] = c64_petscii_to_scr(ch);
        line_has_content = 1;
    }

    if (!has_more && line_has_content)
    {
        if (lines_seen < skip)
        {
            lines_seen++;
        }
        else if (row_count < TXT_PAGE_ROWS)
        {
            for (i = 0; i < ROW_WIDTH; ++i)
            {
                tx_put(txt_line_buf[i]);
            }
            row_count++;
        }
        else
        {
            has_more = 1;
        }
    }

    if (cur_txt_page > 0)
    {
        flags |= DIR_FLAG_HAS_PREV;
    }
    if (has_more)
    {
        flags |= DIR_FLAG_HAS_NEXT;
    }
    if (is_ntsc)
    {
        flags |= DIR_FLAG_IS_NTSC;
    }

    cur_txt_has_more = has_more;
    tx_buf[0] = flags;
    tx_buf[1] = row_count;
    mock_state = STATE_TXT_PAGE;
    mock_cmd = CMD_TXT_PAGE;
}

static void handle_dir_select(uint8_t idx)
{
    uint8_t dir_id = dir_stack[dir_depth];
    uint8_t in_subdir = (dir_depth > 0) ? 1 : 0;
    uint8_t row0_parent = (in_subdir && cur_page == 0) ? 1 : 0;
    uint8_t fat_skip = compute_fat_skip(in_subdir, cur_page);
    uint8_t dir_total = dir_counts[dir_id];
    uint8_t entry_idx;
    uint8_t i;
    const MockEntry *e;

    cur_selected = idx;

    if (row0_parent && idx == 0)
    {
        dir_depth--;
        cur_page = 0;
        cur_selected = 0;
        queue_dir_page();
        return;
    }

    entry_idx = (uint8_t)(fat_skip + idx - row0_parent);
    if (entry_idx >= dir_total || dir_tables[dir_id] == (const MockEntry *)0)
    {
        queue_dir_page();
        return;
    }

    e = dir_tables[dir_id];
    for (i = 0; i < entry_idx; ++i)
    {
        ++e;
    }

    if (e->kind == KIND_DIR)
    {
        if (dir_depth < MAX_DIR_DEPTH)
        {
            dir_depth++;
            dir_stack[dir_depth] = e->arg;
            cur_page = 0;
            cur_selected = 0;
        }
        queue_dir_page();
    }
    else if (e->kind == KIND_UPD_OK)
    {
        queue_upd_confirm(e->arg);
    }
    else if (e->kind == KIND_UPD_PAL_ONLY)
    {
        if (is_ntsc)
        {
            queue_banner(CMD_WARNING, STATE_WARNING, "Blocked: PAL-only v1.0/v1.1");
        }
        else
        {
            queue_upd_confirm(e->arg);
        }
    }
    else if (e->kind == KIND_UPD_BAD_SIZE)
    {
        queue_banner(CMD_WARNING, STATE_WARNING, "UPD error: file must be 64 KB");
    }
    else if (e->kind == KIND_UPD_NO_MARKER)
    {
        queue_banner(CMD_WARNING, STATE_WARNING, "UPD error: missing KFF marker");
    }
    else if (e->kind == KIND_TXT)
    {
        cur_txt_id = e->arg;
        cur_txt_page = 0;
        queue_txt_page();
    }
    else
    {
        queue_banner(CMD_WARNING, STATE_WARNING, "Select a .UPD, .TXT, or DIR");
    }
}

static void mock_ensure_init(void)
{
    if (!initialized)
    {
        initialized = 1;
        is_ntsc = (KERNAL_PALNTS == 0) ? 1 : 0;
        dir_depth = 0;
        dir_stack[0] = DIR_ROOT;
        cur_page = 0;
        cur_selected = 0;
        ping_count = 0;
        last_echo = 0;
        mock_state = STATE_BOOT_SYNC;
        mock_cmd = CMD_SYNC;
        mock_last_reply = CMD_NONE;
        tx_reset();
        rx_pos = 0;
    }
}

static void sync_err_put_hex(uint8_t col, uint8_t val)
{
    static const char hex[] = "0123456789ABCDEF";
    SCREEN_RAM[col] = c64_petscii_to_scr((uint8_t)hex[val >> 4]);
    COLOR_RAM[col] = 1;
    SCREEN_RAM[col + 1] = c64_petscii_to_scr((uint8_t)hex[val & 0x0F]);
    COLOR_RAM[col + 1] = 1;
}

static void sync_err_halt(uint8_t expected, uint8_t actual)
{
    static const char prefix[] = "SYNC ERR: EXP $   GOT $  ";
    uint8_t i;

    VIC_BORDER = 2; /* Red border signals Mailbox handshake contract violation */
    for (i = 0; prefix[i] != '\0'; ++i)
    {
        SCREEN_RAM[i] = c64_petscii_to_scr((uint8_t)prefix[i]);
        COLOR_RAM[i] = 2;
    }
    sync_err_put_hex(15, expected);
    sync_err_put_hex(23, actual);
    for (;;)
    {
    }
}

/* --- Public KFF Mailbox interface (matches types.h) --- */

uint8_t __fastcall__ kff_read_id(void)
{
    mock_ensure_init();
    return KFF_ID_VALUE;
}

uint8_t __fastcall__ kff_ram_test(uint8_t val)
{
    mock_ensure_init();
    ram_scratch = val;
    return ram_scratch;
}

uint8_t __fastcall__ kff_wait_cmd(uint8_t prev_reply)
{
    mock_ensure_init();
    if (prev_reply != mock_last_reply)
    {
        sync_err_halt(mock_last_reply, prev_reply);
    }
    return mock_cmd;
}

uint8_t __fastcall__ kff_read_byte(void)
{
    uint8_t b = 0;
    mock_ensure_init();
    if (tx_pos < tx_len)
    {
        b = tx_buf[tx_pos];
        tx_pos++;
    }
    return b;
}

void __fastcall__ kff_write_byte(uint8_t byte)
{
    mock_ensure_init();
    if (rx_pos < RX_BUF_SIZE)
    {
        rx_buf[rx_pos] = byte;
        rx_pos++;
    }
}

void __fastcall__ kff_write_reply(uint8_t reply)
{
    uint8_t rx0 = rx_buf[0];

    mock_ensure_init();
    mock_last_reply = reply;
    rx_pos = 0;

    if (mock_state == STATE_BOOT_SYNC)
    {
        queue_banner(CMD_MESSAGE, STATE_BOOT_BANNER,
                     "PRG Test Mode: Mock STM32 + Virtual SD");
    }
    else if (mock_state == STATE_BOOT_BANNER)
    {
        wait_frames_or_key(50);
        queue_dir_page();
    }
    else if (mock_state == STATE_DIR_PAGE)
    {
        if (reply == REPLY_DIR_NEXT)
        {
            if (cur_has_more)
            {
                cur_page++;
                cur_selected = 0;
            }
            queue_dir_page();
        }
        else if (reply == REPLY_DIR_PREV)
        {
            if (cur_page > 0)
            {
                cur_page--;
                cur_selected = 0;
            }
            queue_dir_page();
        }
        else if (reply == REPLY_DIR_UP)
        {
            if (dir_depth > 0)
            {
                dir_depth--;
                cur_page = 0;
                cur_selected = 0;
            }
            queue_dir_page();
        }
        else if (reply == REPLY_SELECT)
        {
            handle_dir_select(rx0);
        }
        else if (reply == REPLY_STATUS)
        {
            ping_count = 0;
            last_echo = 0;
            queue_status_packet();
        }
        else if (reply == REPLY_RESET)
        {
            prg_soft_reset();
        }
        else
        {
            queue_dir_page();
        }
    }
    else if (mock_state == STATE_WARNING)
    {
        queue_dir_page();
    }
    else if (mock_state == STATE_UPD_CONFIRM)
    {
        if (reply == REPLY_CONFIRM_OK)
        {
            tx_reset();
            mock_state = STATE_UPD_FLASHING;
            mock_cmd = CMD_UPD_FLASHING;
        }
        else
        {
            queue_dir_page();
        }
    }
    else if (mock_state == STATE_UPD_FLASHING)
    {
        wait_frames_or_key(100);
        prg_soft_reset();
    }
    else if (mock_state == STATE_STATUS)
    {
        if (reply == REPLY_PING)
        {
            ping_count++;
            last_echo = (uint8_t)(rx0 ^ 0x5A);
            queue_status_packet();
        }
        else if (reply == REPLY_RESET)
        {
            prg_soft_reset();
        }
        else
        {
            queue_dir_page();
        }
    }
    else if (mock_state == STATE_TXT_PAGE)
    {
        if (reply == REPLY_DIR_NEXT)
        {
            if (cur_txt_has_more)
            {
                cur_txt_page++;
            }
            queue_txt_page();
        }
        else if (reply == REPLY_DIR_PREV)
        {
            if (cur_txt_page > 0)
            {
                cur_txt_page--;
            }
            queue_txt_page();
        }
        else if (reply == REPLY_RESET)
        {
            prg_soft_reset();
        }
        else
        {
            queue_dir_page();
        }
    }
    else
    {
        queue_dir_page();
    }
}
