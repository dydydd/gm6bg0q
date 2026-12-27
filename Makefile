KDIR ?= /usr/lib/modules/$(shell uname -r)/build
KERNEL_RUSTC ?= rustc
MODULE_DIR := $(CURDIR)/target/kmod

.PHONY: check cli module
check:
	cargo fmt --check
	rustfmt --edition 2024 --config skip_children=true --check gm6_logic.rs
	cargo test --locked --offline
	cargo clippy --locked --offline --all-targets -- -D warnings
	mkdir -p target
	rustc --edition 2024 --crate-type staticlib -D warnings -C panic=abort -O gm6_logic.rs -o target/libgm6_check.a
	$(CC) -std=c11 -Wall -Wextra -Werror tests/transport.c target/libgm6_check.a -o target/check-transport
	target/check-transport
	python3 -IB tests/test_ap.py
	python3 -IB tests/test_curve.py
	python3 -IB tests/test_smoke.py -b
	python3 -IB tests/test_dkms.py

cli:
	cargo build --release --locked --offline

module:
	grep -qx 'CONFIG_RUST=y' "$(KDIR)/.config"
	test "$$($(KERNEL_RUSTC) --version)" = "$$(sed -n 's/^CONFIG_RUSTC_VERSION_TEXT="\(.*\)"$$/\1/p' "$(KDIR)/.config")"
	mkdir -p "$(MODULE_DIR)/src"
	cp Kbuild linux.c gm6_logic.rs "$(MODULE_DIR)/"
	cp src/control.rs src/device.rs src/keyseq.rs src/lighting.rs src/limits.rs src/manual.rs src/monitor.rs src/power.rs src/resume.rs "$(MODULE_DIR)/src/"
	$(MAKE) -C "$(KDIR)" M="$(MODULE_DIR)" RUSTC="$(KERNEL_RUSTC)" modules
	test "$$(grep -oE -- '--edition=[0-9]+' "$(MODULE_DIR)/.gm6_logic.o.cmd")" = '--edition=2024'
	! nm -u "$(MODULE_DIR)/gm6_logic.o" | grep -E 'panicking|panic_const'
	modinfo -F vermagic "$(MODULE_DIR)/gm6bg0q.ko"
