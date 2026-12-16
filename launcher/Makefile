CC65 := cc65
CA65 := ca65
LD65 := ld65

V ?= 0
MSG_PREFIX ?=

BUILD_DIR := build
VERSION_H := $(BUILD_DIR)/version.h
TARGET := $(BUILD_DIR)/yiearfirmware_launcher.bin
PRG_TARGET := $(BUILD_DIR)/yiearfirmware_launcher.prg

COMMON_OBJS := \
	$(BUILD_DIR)/runtime.o \
	$(BUILD_DIR)/main.o

CRT_OBJS := \
	$(BUILD_DIR)/crt0.o \
	$(BUILD_DIR)/comm.o \
	$(COMMON_OBJS)

PRG_OBJS := \
	$(BUILD_DIR)/crt0_prg.o \
	$(BUILD_DIR)/mock_stm32.o \
	$(COMMON_OBJS)

COLOR_CHECK = [ -z "$${NO_COLOR:-}" ] && [ "$${TERM:-}" != "dumb" ] && { [ -t 1 ] || { [ -n "$${CLICOLOR_FORCE:-}" ] && [ "$${CLICOLOR_FORCE}" != "0" ]; }; }

ifneq ($(filter-out 0,$(V)),)
  Q :=
  define LOG_TRANS
  endef
  define LOG_LINK
  endef
  define LOG_CLEAN
  endef
else
  Q := @
  define LOG_TRANS
	@if $(COLOR_CHECK); then \
		printf '  \033[1;36m%-7s\033[0m %s \033[2m->\033[0m %s\n' '$(1)' '$(MSG_PREFIX)$(2)' '$(MSG_PREFIX)$(3)'; \
	else \
		printf '  %-7s %s -> %s\n' '$(1)' '$(MSG_PREFIX)$(2)' '$(MSG_PREFIX)$(3)'; \
	fi
  endef
  define LOG_LINK
	@if $(COLOR_CHECK); then \
		printf '  \033[1;36m%-7s\033[0m %s\n' '$(1)' '$(MSG_PREFIX)$(2)'; \
	else \
		printf '  %-7s %s\n' '$(1)' '$(MSG_PREFIX)$(2)'; \
	fi
  endef
  define LOG_CLEAN
	@if $(COLOR_CHECK); then \
		printf '  \033[1;33m%-7s\033[0m %s\n' 'CLEAN' '$(MSG_PREFIX)$(1)'; \
	else \
		printf '  %-7s %s\n' 'CLEAN' '$(MSG_PREFIX)$(1)'; \
	fi
  endef
endif

.PHONY: all bin prg clean

all: $(TARGET) $(PRG_TARGET)
	@:

bin: $(TARGET)
	@:

prg: $(PRG_TARGET)
	@:

$(BUILD_DIR):
	$(Q)mkdir -p $(BUILD_DIR)

$(VERSION_H): ../Cargo.toml | $(BUILD_DIR)
	$(call LOG_LINK,GEN,$@)
	$(Q)awk ' \
		{ sub(/\r$$/, "") } \
		/^\[/ { in_pkg = ($$0 == "[workspace.package]") } \
		in_pkg && /^version[ \t]*=/ { \
			gsub(/^[^"]*"|".*$$/, ""); \
			full = $$0; \
			has_pre = (index(full, "-") > 0); \
			split(full, v, "."); \
			maj = v[1] + 0; min = v[2] + 0; pat = v[3] + 0; \
			if (maj > 15 || min > 15) { print "error: major/minor version must fit in 4 bits (0..=15)" > "/dev/stderr"; bad = 1; exit 1 } \
			short = (!has_pre && pat == 0) ? (maj "." min) : full; \
			byte = maj * 16 + min; \
			printf "#ifndef YIEARFIRMWARE_VERSION_H\n"; \
			printf "#define YIEARFIRMWARE_VERSION_H\n"; \
			printf "#define FW_VERSION_MAJOR %d\n", maj; \
			printf "#define FW_VERSION_MINOR %d\n", min; \
			printf "#define FW_VERSION_PATCH %d\n", pat; \
			printf "#define FW_VERSION_STR   \"%s\"\n", short; \
			printf "#define FW_VERSION_BYTE  0x%02X\n", byte; \
			printf "#endif\n"; \
			found = 1; exit 0 \
		} \
		END { if (bad) exit 1; if (!found) { print "error: [workspace.package] version not found in ../Cargo.toml" > "/dev/stderr"; exit 1 } } \
	' $< > $@.tmp && mv $@.tmp $@ || { rm -f $@.tmp; exit 1; }

$(BUILD_DIR)/main.s: src/main.c include/types.h $(VERSION_H) | $(BUILD_DIR)
	$(call LOG_TRANS,CC65,$<,$@)
	$(Q)$(CC65) -t c64 -O --static-locals -Iinclude -I$(BUILD_DIR) -o $@ $<

$(BUILD_DIR)/main.o: $(BUILD_DIR)/main.s include/longbranch.mac | $(BUILD_DIR)
	$(call LOG_TRANS,CA65,$<,$@)
	$(Q)$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/mock_stm32.s: src/mock_stm32.c include/types.h $(VERSION_H) | $(BUILD_DIR)
	$(call LOG_TRANS,CC65,$<,$@)
	$(Q)$(CC65) -t c64 -O --static-locals -Iinclude -I$(BUILD_DIR) -o $@ $<

$(BUILD_DIR)/mock_stm32.o: $(BUILD_DIR)/mock_stm32.s include/longbranch.mac | $(BUILD_DIR)
	$(call LOG_TRANS,CA65,$<,$@)
	$(Q)$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/crt0.o: src/crt0.s | $(BUILD_DIR)
	$(call LOG_TRANS,CA65,$<,$@)
	$(Q)$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/crt0_prg.o: src/crt0_prg.s | $(BUILD_DIR)
	$(call LOG_TRANS,CA65,$<,$@)
	$(Q)$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/runtime.o: src/runtime.s | $(BUILD_DIR)
	$(call LOG_TRANS,CA65,$<,$@)
	$(Q)$(CA65) -t c64 -Iinclude -o $@ $<

$(BUILD_DIR)/comm.o: src/comm.s | $(BUILD_DIR)
	$(call LOG_TRANS,CA65,$<,$@)
	$(Q)$(CA65) -t c64 -Iinclude -o $@ $<

$(TARGET): $(CRT_OBJS) ld.crt.cfg
	$(call LOG_LINK,LD65,$@)
	$(Q)$(LD65) -o $@ -m $(BUILD_DIR)/yiearfirmware_launcher.map -C ld.crt.cfg $(CRT_OBJS)

$(PRG_TARGET): $(PRG_OBJS) ld.prg.cfg
	$(call LOG_LINK,LD65,$@)
	$(Q)$(LD65) -o $@ -m $(BUILD_DIR)/yiearfirmware_launcher_prg.map -C ld.prg.cfg $(PRG_OBJS)

clean:
	$(call LOG_CLEAN,$(BUILD_DIR)/)
	$(Q)rm -rf $(BUILD_DIR)
