/* YieArFirmware Milestone 1 Minimal Launcher & Bus Timing Verification UI */

#include "types.h"

#define VIC_BORDER (*(volatile uint8_t *)0xD020)
#define VIC_BG (*(volatile uint8_t *)0xD021)
#define CH_CLEAR 0x93
#define CH_HOME 0x13
#define CH_RETURN 0x0D
#define CH_WHITE 0x05
#define CH_CYAN 0x9F
#define CH_LTGREEN 0x99
#define CH_LTRED 0x96
#define CH_YELLOW 0x9E

static const char hex_digits[] = "0123456789ABCDEF";
static uint8_t status_buf[8];

static void print_str(const char *s)
{
    while (*s)
    {
        c64_chrout(*s++);
    }
}

static void print_hex8(uint8_t v)
{
    c64_chrout('$');
    c64_chrout(hex_digits[v >> 4]);
    c64_chrout(hex_digits[v & 0x0F]);
}

static void print_hex16(uint16_t v)
{
    c64_chrout('$');
    c64_chrout(hex_digits[(v >> 12) & 0x0F]);
    c64_chrout(hex_digits[(v >> 8) & 0x0F]);
    c64_chrout(hex_digits[(v >> 4) & 0x0F]);
    c64_chrout(hex_digits[v & 0x0F]);
}

static void print_u16_dec(uint16_t v)
{
    static uint8_t digits[5];
    uint8_t i = 0;

    if (v == 0)
    {
        c64_chrout('0');
        return;
    }

    while (v > 0)
    {
        uint16_t q = 0;
        while (v >= 10)
        {
            v -= 10;
            q++;
        }
        digits[i++] = (uint8_t)('0' + v);
        v = q;
    }

    while (i > 0)
    {
        c64_chrout(digits[--i]);
    }
}

static void draw_header(uint8_t id_val, uint8_t ram_ok)
{
    // Set VIC-II border and background color to black
    VIC_BORDER = 0;
    VIC_BG = 0;

    // Clear screen and set text color to cyan
    c64_chrout(CH_CLEAR);
    c64_chrout(CH_CYAN);

    // 40-column lines auto-wrap on C64 BSOUT; omit trailing \n to avoid extra blank rows.
    print_str("========================================");
    print_str("    YieArFirmware v0.1 (Milestone 1)\n");
    print_str("========================================\n");

    // Check for cartridge ID
    c64_chrout(CH_WHITE);
    print_str("KFF ID ($DE09) : ");
    print_hex8(id_val);

    if (id_val == KFF_ID_VALUE)
    {
        c64_chrout(CH_LTGREEN);
        print_str(" OK\n");
    }
    else
    {
        c64_chrout(CH_LTRED);
        print_str(" MISMATCH\n");
    }

    // Check for IO1 RAM
    c64_chrout(CH_WHITE);
    print_str("IO1 RAM ($DE03): ");

    if (ram_ok)
    {
        c64_chrout(CH_LTGREEN);
        print_str("OK\n");
    }
    else
    {
        c64_chrout(CH_LTRED);
        print_str("FAIL\n");
    }
}

static void draw_status(uint8_t expected_echo, uint8_t has_pinged)
{
    uint16_t phi2_ticks = (uint16_t)status_buf[1] | ((uint16_t)status_buf[2] << 8);
    uint16_t ping_count = (uint16_t)status_buf[4] | ((uint16_t)status_buf[5] << 8);
    uint8_t last_echo = status_buf[6];
    uint8_t i;

    // Move cursor down from home to row 6
    c64_chrout(CH_HOME);
    for (i = 0; i < 6; ++i)
    {
        c64_chrout(0x11); // Cursor down
    }

    c64_chrout(CH_WHITE);
    print_str("SYNC HANDSHAKE : ");
    c64_chrout(CH_LTGREEN);
    print_str("OK  \n");

    c64_chrout(CH_WHITE);
    print_str("VIDEO STANDARD : ");
    c64_chrout(CH_YELLOW);
    if (status_buf[0])
    {
        print_str("NTSC\n");
    }
    else
    {
        print_str("PAL \n");
    }

    c64_chrout(CH_WHITE);
    print_str("PHI2 PERIOD    : ");
    c64_chrout(CH_YELLOW);
    print_u16_dec(phi2_ticks);
    print_str(" TICKS   \n");

    c64_chrout(CH_WHITE);
    print_str("PING COUNT     : ");
    c64_chrout(CH_YELLOW);
    print_hex16(ping_count);
    print_str("    \n");

    c64_chrout(CH_WHITE);
    print_str("ECHO VERIFY    : ");
    print_hex8(last_echo);
    if (!has_pinged)
    {
        c64_chrout(CH_WHITE);
        print_str(" (IDLE)    \n");
    }
    else if (last_echo == expected_echo)
    {
        c64_chrout(CH_LTGREEN);
        print_str(" MATCH     \n");
    }
    else
    {
        c64_chrout(CH_LTRED);
        print_str(" MISMATCH  \n");
    }

    c64_chrout(CH_CYAN);
    print_str("\n[SPACE] PING STM32   [R] RESET\n");
    print_str("[MENU BUTTON] HARDWARE RESET TO MENU\n");
}

void main(void)
{
    uint8_t id_val;
    uint8_t ram_ok;
    uint8_t cmd;
    uint8_t prev_reply;
    uint8_t key;
    uint8_t i;
    uint8_t tx_byte = 0x10;
    uint8_t expected_echo = 0x00;
    uint8_t has_pinged = 0;

    id_val = kff_read_id();
    ram_ok = (kff_ram_test(0x5A) == 0x5A) && (kff_ram_test(0xA5) == 0xA5);
    draw_header(id_val, ram_ok);

    // Wait for STM32 CMD_SYNC (cold boot) or CMD_STATUS (already running, e.g. PRG test),
    // then reply REPLY_OK so STM32 stages a fresh StatusPacket at read_ptr = 0.
    do
    {
        cmd = kff_wait_cmd(CMD_NONE);
    } while (cmd != CMD_SYNC && cmd != CMD_STATUS);

    kff_write_reply(REPLY_OK);
    prev_reply = REPLY_OK;

    // Interactive status & ping-echo verification loop
    for (;;)
    {
        // Wait for STM32 to send CMD_STATUS
        while (kff_wait_cmd(prev_reply) != CMD_STATUS)
        {
        }

        // Read StatusPacket from STM32 into status_buf
        for (i = 0; i < 8; ++i)
        {
            status_buf[i] = kff_read_byte();
        }

        draw_status(expected_echo, has_pinged);

        // Wait for user input to trigger next STM32 bus transaction
        for (;;)
        {
            key = c64_getin();

            if (key == ' ')
            {
                tx_byte++;
                expected_echo = tx_byte ^ 0x5A;
                has_pinged = 1;
                kff_write_byte(tx_byte);
                kff_write_reply(REPLY_PING);
                prev_reply = REPLY_PING;
                break;
            }
            else if (key == 'r' || key == 'R')
            {
                kff_write_reply(REPLY_RESET);
                for (;;)
                {
                }
            }
        }
    }
}
