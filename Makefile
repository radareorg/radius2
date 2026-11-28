PREFIX?=/usr/local
DESTDIR?=
BINDIR=$(DESTDIR)$(PREFIX)/bin/

all:
	cargo b -r

clean:
	rm -rf b

install:
	mkdir -p $(BINDIR)
	cp -f b/target/release/radius2 $(BINDIR)/radius2

uninstall:
	rm -f $(BINDIR)/radius2

.PHONY: all clean install uninstall
