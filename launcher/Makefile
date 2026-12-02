CA65 := ca65
LD65 := ld65

BUILD_DIR := build
TARGET := $(BUILD_DIR)/yiearflash_launcher.bin

.PHONY: all clean

all: $(TARGET)

$(BUILD_DIR):
	mkdir -p $(BUILD_DIR)

$(BUILD_DIR)/crt0.o: src/crt0.s | $(BUILD_DIR)
	$(CA65) -t c64 -o $@ $<

$(TARGET): $(BUILD_DIR)/crt0.o ld.crt.cfg
	$(LD65) -o $@ -m $(BUILD_DIR)/yiearflash_launcher.map -C ld.crt.cfg $(BUILD_DIR)/crt0.o

clean:
	rm -rf $(BUILD_DIR)
