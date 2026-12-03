CC65 := cc65
CA65 := ca65
LD65 := ld65

BUILD_DIR := build
TARGET := $(BUILD_DIR)/yiearfirmware_launcher.bin

OBJS := \
	$(BUILD_DIR)/crt0.o \
	$(BUILD_DIR)/comm.o \
	$(BUILD_DIR)/main.o

.PHONY: all clean

all: $(TARGET)

$(BUILD_DIR):
	mkdir -p $(BUILD_DIR)

$(BUILD_DIR)/main.s: src/main.c include/types.h | $(BUILD_DIR)
	$(CC65) -t c64 -O --static-locals -Iinclude -o $@ $<

$(BUILD_DIR)/main.o: $(BUILD_DIR)/main.s include/longbranch.mac | $(BUILD_DIR)
	$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/crt0.o: src/crt0.s | $(BUILD_DIR)
	$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/comm.o: src/comm.s | $(BUILD_DIR)
	$(CA65) -t c64 -Iinclude -o $@ $<

$(TARGET): $(OBJS) ld.crt.cfg
	$(LD65) -o $@ -m $(BUILD_DIR)/yiearfirmware_launcher.map -C ld.crt.cfg $(OBJS)

clean:
	rm -rf $(BUILD_DIR)
