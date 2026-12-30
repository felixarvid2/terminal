BLOOD ?= blood
export BLOOD_CPU ?= generic
export BLOOD_CC ?= $(CURDIR)/packaging/clang-gtk
BIN ?= build/ai-terminal-blood
TARGET ?=
FLAGS = --frozen --offline $(if $(TARGET),--target $(TARGET))

.PHONY: all deps dev build check test lint integration wayland accessibility deb
all: build

deps:
	$(BLOOD) pkg fetch

dev: deps
	mkdir -p "$(dir $(BIN))"
	$(BLOOD) build --dev $(FLAGS) -o "$(BIN)"

build: deps
	mkdir -p "$(dir $(BIN))"
	$(BLOOD) build --release $(FLAGS) -o "$(BIN)"

check: deps
	$(BLOOD) check --frozen --offline

test: check
	$(BLOOD) test --frozen --offline

lint: deps
	$(BLOOD) lint --frozen

integration: build
	python3 tests/keeper.py "$(BIN)"
	tests/agent.sh "$(BIN)"
	xvfb-run -a -s '-screen 0 1280x900x24' python3 tests/reattach.py "$(BIN)"
	xvfb-run -a -s '-screen 0 1280x900x24' python3 tests/window.py "$(BIN)"

wayland: build
	dbus-run-session -- xvfb-run -a python3 tests/wayland.py "$(BIN)"

accessibility: build
	dbus-run-session -- xvfb-run -a /usr/bin/python3 tests/accessibility.py "$(BIN)"

deb: build
	packaging/deb.sh "$(BIN)"
