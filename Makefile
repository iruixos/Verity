CARGO ?= cargo
CARGO_TARGET_DIR ?= target
PREFIX ?= /usr
BINARY ?= $(CARGO_TARGET_DIR)/release/verity
OUT ?= dist
PYTHON ?= python3

.PHONY: all build test check stage packages appimage source
all: build
build:
	$(CARGO) build --locked --release -p verity
test:
	$(CARGO) test --locked --workspace
check:
	$(CARGO) fmt --all --check
	$(CARGO) clippy --locked --workspace --all-targets --all-features -- -D warnings
	$(PYTHON) -IB tests/launcher.py
	$(PYTHON) -IB tests/contrast.py
	appstreamcli validate --no-net packaging/linux/*.xml
stage:
	@test -n "$(DESTDIR)" || (echo "Set DESTDIR to an empty staging directory"; exit 1)
	$(PYTHON) -IB tools/stage.py --binary "$(BINARY)" --destdir "$(DESTDIR)" --prefix "$(PREFIX)"
packages:
	$(PYTHON) -IB packaging/linux/packages.py --binary "$(BINARY)" --out "$(OUT)"
appimage:
	$(CARGO) build --locked --release -p verity-core --bin verity-restart
	$(PYTHON) -IB packaging/appimage/build.py --binary "$(BINARY)" --out "$(OUT)"
source:
	$(PYTHON) -IB tools/source.py --out "$(OUT)"
