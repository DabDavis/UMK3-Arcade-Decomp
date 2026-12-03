# UMK3 arcade (rev L1.2) reverse-engineering workspace
ZIP ?= /opt/fightcade/emulator/fbneo/ROMs/umk3.zip

all: build/umk3_l12.asm build/umk3_l12.flow.asm

build/umk3_l12_prog.bin: tools/prep_rom.py | build
	python3 -I tools/prep_rom.py $(ZIP) $@

build/tms34010-dasm: tools/dasm/main.cpp tools/dasm/emu.h tools/dasm/mame/34010dsm.cpp tools/dasm/mame/34010dsm.h | build
	g++ -std=c++17 -O2 -Wall -Itools/dasm -Itools/dasm/mame -o $@ tools/dasm/main.cpp tools/dasm/mame/34010dsm.cpp

# Linear sweep of the whole ROM: data regions will show up as junk instructions.
build/umk3_l12.asm: build/tms34010-dasm build/umk3_l12_prog.bin
	build/tms34010-dasm build/umk3_l12_prog.bin > $@

# Decode at every word address, then follow control flow from the vectors.
build/umk3_l12.table.tsv: build/tms34010-dasm build/umk3_l12_prog.bin
	build/tms34010-dasm build/umk3_l12_prog.bin --table > $@

build/umk3_l12.flow.asm: tools/flow.py symbols.txt build/umk3_l12.table.tsv
	python3 -I tools/flow.py build/umk3_l12.table.tsv symbols.txt build/umk3_l12.flow build/umk3_l12_prog.bin

coverage: build/umk3_l12.flow.asm
	python3 -I tools/coverage.py build/umk3_l12.flow build/umk3_l12.table.tsv

build:
	mkdir -p build

clean:
	rm -rf build

.PHONY: all clean coverage
