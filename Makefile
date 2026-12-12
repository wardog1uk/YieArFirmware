CARGO ?= cargo
V ?= 0

.DEFAULT_GOAL := all
.NOTPARALLEL:
.PHONY: all upd prg launcher test size clean help

COLOR_CHECK = [ -z "$${NO_COLOR:-}" ] && [ "$${TERM:-}" != "dumb" ] && { [ -t 1 ] || { [ -n "$${CLICOLOR_FORCE:-}" ] && [ "$${CLICOLOR_FORCE}" != "0" ]; }; }

ifneq ($(filter-out 0,$(V)),)
  Q :=
  CARGO_QUIET :=
  SUBMAKE_FLAGS := V=1
  XTASK_FLAGS := --verbose
  define LOG_CLEAN
  endef
else
  Q := @
  CARGO_QUIET := -q
  SUBMAKE_FLAGS := --no-print-directory V=0
  XTASK_FLAGS :=
  define LOG_CLEAN
	@if $(COLOR_CHECK); then \
		printf '  \033[1;33m%-7s\033[0m %s\n' 'CLEAN' '$(1)'; \
	else \
		printf '  %-7s %s\n' 'CLEAN' '$(1)'; \
	fi
  endef
endif

define LOG_BANNER
	@if $(COLOR_CHECK); then \
		printf '\033[1;36m==>\033[0m \033[1mYieArFirmware\033[0m \033[2m·\033[0m \033[1m%s\033[0m\n' '$(1)'; \
	else \
		printf '==> YieArFirmware · %s\n' '$(1)'; \
	fi
endef

define LOG_OK
	@if $(COLOR_CHECK); then \
		printf '  \033[1;32m%-7s\033[0m %s\n' 'OK' '$(1)'; \
	else \
		printf '  %-7s %s\n' 'OK' '$(1)'; \
	fi
endef

define LOG_FINISH
	@if $(COLOR_CHECK); then \
		printf '\n\033[1;32m✓\033[0m \033[1m%s\033[0m\n' '$(1)'; \
	else \
		printf '\n✓ %s\n' '$(1)'; \
	fi
endef

all:
	$(Q)$(CARGO) $(CARGO_QUIET) xtask build-all $(XTASK_FLAGS)

upd:
	$(Q)$(CARGO) $(CARGO_QUIET) xtask build-upd $(XTASK_FLAGS)

prg:
	$(Q)$(CARGO) $(CARGO_QUIET) xtask build-prg $(XTASK_FLAGS)

launcher:
	$(call LOG_BANNER,Build Launcher)
	$(Q)$(MAKE) $(SUBMAKE_FLAGS) -C launcher MSG_PREFIX=launcher/ all
	$(call LOG_OK,launcher/build/yiearfirmware_launcher.bin)
	$(call LOG_OK,launcher/build/yiearfirmware_launcher.prg)
	$(call LOG_FINISH,Launcher build succeeded)

test:
	$(call LOG_BANNER,Host Tests)
	$(Q)$(CARGO) test

size:
	$(Q)$(CARGO) $(CARGO_QUIET) xtask size

clean:
	$(call LOG_BANNER,Clean)
	$(call LOG_CLEAN,target/ (Rust workspace))
	$(Q)$(CARGO) clean $(CARGO_QUIET)
	$(Q)$(MAKE) $(SUBMAKE_FLAGS) -C launcher MSG_PREFIX=launcher/ clean
	$(call LOG_FINISH,Clean complete)

help:
	$(call LOG_BANNER,Build Targets)
	@if $(COLOR_CHECK); then \
		printf '\n  \033[2mUsage:\033[0m make [target] [V=1] [NO_COLOR=1]\n'; \
		printf '\n\033[2m──\033[0m \033[1mTargets\033[0m \033[2m─────────────────────────────────────────────────────────────\033[0m\n'; \
		printf '  \033[1;36m%-10s\033[0m %s \033[2m[default]\033[0m\n' 'all' 'Build full project (.upd firmware image + launcher .prg)'; \
		printf '  \033[1;36m%-10s\033[0m %s\n' 'upd'      'Build and validate the 64 KB .upd firmware image'; \
		printf '  \033[1;36m%-10s\033[0m %s\n' 'prg'      'Build the standalone C64 launcher .prg'; \
		printf '  \033[1;36m%-10s\033[0m %s\n' 'launcher' 'Build the C64 launcher artifacts (.bin and .prg)'; \
		printf '  \033[1;36m%-10s\033[0m %s\n' 'test'     'Run host unit tests'; \
		printf '  \033[1;36m%-10s\033[0m %s\n' 'size'     'Show Flash/RAM size budget report'; \
		printf '  \033[1;36m%-10s\033[0m %s\n' 'clean'    'Remove all Rust and launcher build artifacts'; \
		printf '  \033[1;36m%-10s\033[0m %s\n' 'help'     'Show this help message'; \
		printf '\n\033[2m──\033[0m \033[1mOptions\033[0m \033[2m─────────────────────────────────────────────────────────────\033[0m\n'; \
		printf '  \033[1m%-12s\033[0m %s\n' 'V=1'        'Show full compiler, linker, and Cargo commands'; \
		printf '  \033[1m%-12s\033[0m %s\n' 'NO_COLOR=1' 'Disable ANSI colors in build output'; \
	else \
		printf '\n  Usage: make [target] [V=1] [NO_COLOR=1]\n'; \
		printf '\n── Targets ─────────────────────────────────────────────────────────────\n'; \
		printf '  %-10s %s [default]\n' 'all' 'Build full project (.upd firmware image + launcher .prg)'; \
		printf '  %-10s %s\n' 'upd'      'Build and validate the 64 KB .upd firmware image'; \
		printf '  %-10s %s\n' 'prg'      'Build the standalone C64 launcher .prg'; \
		printf '  %-10s %s\n' 'launcher' 'Build the C64 launcher artifacts (.bin and .prg)'; \
		printf '  %-10s %s\n' 'test'     'Run host unit tests'; \
		printf '  %-10s %s\n' 'size'     'Show Flash/RAM size budget report'; \
		printf '  %-10s %s\n' 'clean'    'Remove all Rust and launcher build artifacts'; \
		printf '  %-10s %s\n' 'help'     'Show this help message'; \
		printf '\n── Options ─────────────────────────────────────────────────────────────\n'; \
		printf '  %-12s %s\n' 'V=1'        'Show full compiler, linker, and Cargo commands'; \
		printf '  %-12s %s\n' 'NO_COLOR=1' 'Disable ANSI colors in build output'; \
	fi
