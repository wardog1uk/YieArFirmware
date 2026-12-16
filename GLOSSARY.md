# YieArFirmware

Cartridge firmware for the Kung Fu Flash hardware that emulates Commodore 64/128 cartridges, browses SD storage, and updates itself in place.

## Language

**Launcher**:
The 16 KB Commodore 64 ROM program that renders the on-screen file browser, status diagnostics, and update prompts, and sends user actions back to the cartridge.
_Avoid_: Menu ROM, C64 UI, frontend

**Mailbox**:
The bidirectional command, reply, and data transfer channel between the Commodore 64 bus and the cartridge microcontroller.
_Avoid_: Comm bus, FIFO layer, protocol handler

**Menu Session**:
The cartridge-side lifecycle that mounts storage, drives the **Launcher** over the **Mailbox** through browsing, diagnostics, and firmware updates, and ends when a payload is launched or the cartridge resets.
_Avoid_: Launcher controller, main loop, menu handler
