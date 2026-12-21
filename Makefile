PREFIX?=/usr/local
DESTDIR?=
BINDIR=$(DESTDIR)$(PREFIX)/bin
CARGO_TARGET_DIR?=target

all:
	cargo b -r

clean:
	cargo clean

install:
	mkdir -p "$(BINDIR)"
	install -m 755 "$(CARGO_TARGET_DIR)/release/radius2" "$(BINDIR)/radius2"

uninstall:
	rm -f "$(BINDIR)/radius2"

.PHONY: all clean install uninstall
