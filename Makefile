CARGO ?= cargo

.DEFAULT_GOAL := all
.NOTPARALLEL:
.PHONY: all upd prg launcher test size clean help

all: upd prg

upd:
	$(CARGO) xtask build-upd

prg:
	$(CARGO) xtask build-prg

launcher:
	$(MAKE) -C launcher all

test:
	$(CARGO) test

size:
	$(CARGO) xtask size

clean:
	$(CARGO) clean
	$(MAKE) -C launcher clean

help:
	@printf '%s\n' \
		'Usage: make [target]' \
		'' \
		'Targets:' \
		'  all       Build the full project (.upd firmware image and launcher .prg) [default]' \
		'  upd       Build and validate the 64 KB .upd firmware image' \
		'  prg       Build the standalone C64 launcher .prg' \
		'  launcher  Build the C64 launcher artifacts (.bin and .prg)' \
		'  test      Run host unit tests' \
		'  size      Show Flash/RAM size budget report' \
		'  clean     Remove all Rust and launcher build artifacts' \
		'  help      Show this help message'
