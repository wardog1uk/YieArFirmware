CC65 := cc65
CA65 := ca65
LD65 := ld65

BUILD_DIR := build
TARGET := $(BUILD_DIR)/yiearfirmware_launcher.bin
PRG_TARGET := $(BUILD_DIR)/yiearfirmware_launcher.prg

COMMON_OBJS := \
	$(BUILD_DIR)/comm.o \
	$(BUILD_DIR)/main.o

CRT_OBJS := \
	$(BUILD_DIR)/crt0.o \
	$(COMMON_OBJS)

PRG_OBJS := \
	$(BUILD_DIR)/crt0_prg.o \
	$(COMMON_OBJS)

.PHONY: all bin prg clean

all: $(TARGET) $(PRG_TARGET)

bin: $(TARGET)

prg: $(PRG_TARGET)

$(BUILD_DIR):
	mkdir -p $(BUILD_DIR)

$(BUILD_DIR)/main.s: src/main.c include/types.h | $(BUILD_DIR)
	$(CC65) -t c64 -O --static-locals -Iinclude -o $@ $<

$(BUILD_DIR)/main.o: $(BUILD_DIR)/main.s include/longbranch.mac | $(BUILD_DIR)
	$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/crt0.o: src/crt0.s | $(BUILD_DIR)
	$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/crt0_prg.o: src/crt0_prg.s | $(BUILD_DIR)
	$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/comm.o: src/comm.s | $(BUILD_DIR)
	$(CA65) -t c64 -Iinclude -o $@ $<

$(TARGET): $(CRT_OBJS) ld.crt.cfg
	$(LD65) -o $@ -m $(BUILD_DIR)/yiearfirmware_launcher.map -C ld.crt.cfg $(CRT_OBJS)

$(PRG_TARGET): $(PRG_OBJS) ld.prg.cfg
	$(LD65) -o $@ -m $(BUILD_DIR)/yiearfirmware_launcher_prg.map -C ld.prg.cfg $(PRG_OBJS)

clean:
	rm -rf $(BUILD_DIR)
