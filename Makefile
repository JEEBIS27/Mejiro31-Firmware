.PHONY: build build-en build-all-up test

build build-en build-all-up: export CC_thumbv6m_none_eabi ?= arm-none-eabi-gcc
build build-en build-all-up: export AR_thumbv6m_none_eabi ?= arm-none-eabi-ar
build:
	cargo build --locked --release --target thumbv6m-none-eabi
	elf2uf2-rs target/thumbv6m-none-eabi/release/mejiro31-rmk mejiro31-rmk.uf2

build-en:
	cargo build --locked --release --target-dir target/en --target thumbv6m-none-eabi --features en-profile
	elf2uf2-rs target/en/thumbv6m-none-eabi/release/mejiro31-rmk mejiro31-rmk-en.uf2

build-all-up:
	cargo build --locked --release --target-dir target/all-up --target thumbv6m-none-eabi --features all-up
	elf2uf2-rs target/all-up/thumbv6m-none-eabi/release/mejiro31-rmk mejiro31-rmk-all-up.uf2

test:
	mkdir -p target/host-tests
	rustc --edition=2024 --test src/debounce.rs -o target/host-tests/debounce
	target/host-tests/debounce
	$(CC) -std=c11 -Wall -Wextra -Werror -Icore tests/chord_repeat.c core/steno.c -o target/host-tests/chord-repeat
	target/host-tests/chord-repeat
	python3 tests/differential.py
