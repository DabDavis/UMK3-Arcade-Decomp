# UMK3 arcade (rev L1.2) reverse-engineering workspace
ZIP ?= /opt/fightcade/emulator/fbneo/ROMs/umk3.zip

all: build/umk3_l12.asm build/umk3_l12.flow.asm

build/umk3_l12_prog.bin: tools/prep_rom.py | build
	python3 -I tools/prep_rom.py $(ZIP) $@

build/umk3_l12_gfx.bin: tools/prep_gfx.py | build
	python3 -I tools/prep_gfx.py $(ZIP) $@

build/umk3_snd.bin: tools/prep_snd.py | build
	python3 -I tools/prep_snd.py $(ZIP) $@

build/umk3_pic.bin: tools/prep_pic.py | build
	python3 -I tools/prep_pic.py $(ZIP) $@

build/tms34010-dasm: tools/dasm/main.cpp tools/dasm/emu.h tools/dasm/mame/34010dsm.cpp tools/dasm/mame/34010dsm.h | build
	g++ -std=c++17 -O2 -Wall -Itools/dasm -Itools/dasm/mame -o $@ tools/dasm/main.cpp tools/dasm/mame/34010dsm.cpp

# Linear sweep of the whole ROM: data regions will show up as junk instructions.
build/umk3_l12.asm: build/tms34010-dasm build/umk3_l12_prog.bin
	build/tms34010-dasm build/umk3_l12_prog.bin > $@

# Decode at every word address, then follow control flow from the vectors.
build/umk3_l12.table.tsv: build/tms34010-dasm build/umk3_l12_prog.bin
	build/tms34010-dasm build/umk3_l12_prog.bin --table > $@

# Static-only analysis: what flow.py finds on its own (used by tracecheck).
build/umk3_l12.static.asm: tools/flow.py symbols.txt build/umk3_l12.table.tsv
	python3 -I tools/flow.py build/umk3_l12.table.tsv symbols.txt build/umk3_l12.static build/umk3_l12_prog.bin

# Main listing: static analysis plus every address executed in MAME traces.
PCS := $(wildcard build/mame/pcs/*.pcs build/pcs/*.pcs)
JUMPS := $(wildcard build/pcs/*.jumps) tools/jumps_read.txt
build/umk3_l12.flow.asm: tools/flow.py symbols.txt build/umk3_l12.table.tsv $(PCS) $(JUMPS) build/umk3_l12.moves.entries
	python3 -I tools/flow.py build/umk3_l12.table.tsv symbols.txt build/umk3_l12.flow build/umk3_l12_prog.bin --entries build/umk3_l12.moves.entries $(PCS) $(if $(JUMPS),--jumps $(JUMPS))

# --- MAME tracing (see README) ---
tracetools: build/pcset

build/pcset: tools/trace/pcset.cpp | build
	g++ -std=c++17 -O2 -Wall -o $@ $<

# How well does the static analysis alone explain every collected trace?
tracecheck: build/umk3_l12.static.asm
	python3 -I tools/trace_compare.py build/umk3_l12.static build/umk3_l12.table.tsv build/mame/pcs/*.pcs

# Special-move lists per character and button (tools/moves.py).
moves: build/umk3_l12.moves.txt
build/umk3_l12.moves.txt build/umk3_l12.moves.entries: tools/moves.py build/umk3_l12_prog.bin
	python3 -I tools/moves.py build/umk3_l12_prog.bin --entries build/umk3_l12.moves.entries > build/umk3_l12.moves.txt

# Attack descriptors per character (tools/attacks.py).
attacks: build/umk3_l12.attacks.txt
build/umk3_l12.attacks.txt: tools/attacks.py build/umk3_l12_prog.bin
	python3 -I tools/attacks.py build/umk3_l12_prog.bin > $@

# Kombo strings per character (tools/kombos.py: close_hp / close_kick's step trees).
kombos: build/umk3_l12.kombos.txt
build/umk3_l12.kombos.txt: tools/kombos.py build/umk3_l12_prog.bin
	python3 -I tools/kombos.py build/umk3_l12_prog.bin > $@

coverage: build/umk3_l12.flow.asm
	python3 -I tools/coverage.py build/umk3_l12.flow build/umk3_l12.table.tsv

# Rust interpreter (rust/): build, and check it in lockstep against MAME.
interp:
	cargo build --release

# The security PIC and the sound board run from their ROMs (PIC=, SND=); pass
# PIC= SND= (empty) to use the stand-ins in hle.rs instead.
PIC ?= $(CURDIR)/build/umk3_pic.bin
SND ?= $(CURDIR)/build/umk3_snd.bin
cpucompare: interp build/umk3_l12_prog.bin build/umk3_l12_gfx.bin build/umk3_pic.bin build/umk3_snd.bin
	PIC=$(PIC) SND=$(SND) tools/cpu_compare.sh $(MAX)

# Executed-address traces from our own runs (umk3 run --pcs, --jumps), used by
# flow.py like the MAME traces (and register-jump targets for the listing): attract mode, a cold boot without CMOS, and the
# scripted sessions in tools/inputs (coin_start runs on to game over and the
# kombat kode screen; test_menu_N opens each test-menu item (8: exit), test_util_N each utilities item with YES, test_adjust_N each game adjustment item, diag_menu_N each diagnostic test, diag_sub_N_M its submenu items; bot_tower is run --bot through two
# whole towers, Motaro, Shao Kahn and the ending, ~6 min (the Novice tower; bot_tower1-3 are
# --tower 1-3, Warrior/Master/Grand Master, each to the ending and into the next game; bot_endurance is
# --tower 2 with tools/inputs/bot_endurance.pokes: P2 KOd in the first endurance round, so its partner walks in); two_on_two plays a 2 on 2 match
# and the 1P game after it; tournament plays the 8 player tournament, the treasures screen,
# Kitana's ending and the credits; ejb_menu_N opens item N of the secret EJB menu). Needs the CMOS that cpucompare saves.
# tools/inputs/moves/NAME.txt (+ NAME.pokes): moves make specials does not do (air specials, held buttons).
# dsw_*: run --dsw (the DIP word, default FD7Dh): dsw_test FD7Ch boots with the test switch on (coin_start's
# inputs then walk the test menu), dsw_coin E9FFh (bits 1, 7, 10, 12: coinage from the DIPs, attract sound off ...),
# dsw_powerup FF7Dh (raw bit 9 set: the power-up tests, powerup_test_dip).
# make specials, make finishers, make treasures and make kodes add build/pcs/specials.*, finishers.*, treasures.* and kodes.* (merged per-run traces).
RUN = target/release/umk3 run build/umk3_l12_prog.bin
DEV = --gfx build/umk3_l12_gfx.bin --snd build/umk3_snd.bin --pic build/umk3_pic.bin
# Explosive kombat (2 on 2 only): the kode's six VS digits poked on two_on_two.txt's VS screen (4077-4310).
KODE_227227 = 1062E10=2@4150,1062E20=2@4150,1062E30=7@4150,1062E40=2@4150,1062E50=2@4150,1062E60=7@4150
KODE_022220 = 1062E10=0@4150,1062E20=2@4150,1062E30=2@4150,1062E40=2@4150,1062E50=2@4150,1062E60=0@4150
pcs: interp build/umk3_l12_prog.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin build/mame/cmos.bin
	mkdir -p build/pcs
	$(RUN) 1500000000 $(DEV) --cmos build/mame/cmos.bin --pcs build/pcs/attract_long.pcs --jumps build/pcs/attract_long.jumps > /dev/null & \
	$(RUN) 300000000 $(DEV) --pcs build/pcs/coldboot.pcs --jumps build/pcs/coldboot.jumps > /dev/null & \
	$(RUN) 420000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/coin_start.txt --pcs build/pcs/coin_start.pcs --jumps build/pcs/coin_start.jumps > /dev/null & \
	$(RUN) 200000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/two_player_normals.txt --pcs build/pcs/two_player.pcs --jumps build/pcs/two_player.jumps > /dev/null & \
	$(RUN) 4500000000 $(DEV) --cmos build/mame/cmos.bin --bot --pcs build/pcs/bot_tower.pcs --jumps build/pcs/bot_tower.jumps > /dev/null & \
	$(RUN) 3500000000 $(DEV) --cmos build/mame/cmos.bin --bot --tower 1 --pcs build/pcs/bot_tower1.pcs --jumps build/pcs/bot_tower1.jumps > /dev/null & \
	$(RUN) 4000000000 $(DEV) --cmos build/mame/cmos.bin --bot --tower 2 --pcs build/pcs/bot_tower2.pcs --jumps build/pcs/bot_tower2.jumps > /dev/null & \
	$(RUN) 3000000000 $(DEV) --cmos build/mame/cmos.bin --bot --tower 2 --poke $$(cat tools/inputs/bot_endurance.pokes) --pcs build/pcs/bot_endurance.pcs --jumps build/pcs/bot_endurance.jumps > /dev/null & \
	$(RUN) 4500000000 $(DEV) --cmos build/mame/cmos.bin --bot --tower 3 --pcs build/pcs/bot_tower3.pcs --jumps build/pcs/bot_tower3.jumps > /dev/null & \
	$(RUN) 1000000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/two_on_two.txt --pcs build/pcs/two_on_two.pcs --jumps build/pcs/two_on_two.jumps > /dev/null & \
	$(RUN) 650000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/two_on_two_timeout.txt --poke $$(cat tools/inputs/two_on_two_timeout.pokes) --pcs build/pcs/two_on_two_timeout.pcs --jumps build/pcs/two_on_two_timeout.jumps > /dev/null & \
	$(RUN) 1000000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/two_on_two.txt --poke $(KODE_227227) --pcs build/pcs/two_on_two_expl.pcs --jumps build/pcs/two_on_two_expl.jumps > /dev/null & \
	$(RUN) 1000000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/two_on_two.txt --poke $(KODE_022220) --pcs build/pcs/two_on_two_expl2.pcs --jumps build/pcs/two_on_two_expl2.jumps > /dev/null & \
	$(RUN) 1000000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/tournament.txt --pcs build/pcs/tournament.pcs --jumps build/pcs/tournament.jumps > /dev/null & \
	$(RUN) 150000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/coin_start.txt --dsw FD7C --pcs build/pcs/dsw_test.pcs --jumps build/pcs/dsw_test.jumps > /dev/null & \
	$(RUN) 420000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/coin_start.txt --dsw E9FF --pcs build/pcs/dsw_coin.pcs --jumps build/pcs/dsw_coin.jumps > /dev/null & \
	$(RUN) 20000000 $(DEV) --cmos build/mame/cmos.bin --dsw FF7D --pcs build/pcs/dsw_powerup.pcs --jumps build/pcs/dsw_powerup.jumps > /dev/null & \
	$(RUN) 400000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/challenger.txt --poke $$(cat tools/inputs/challenger.pokes) --pcs build/pcs/challenger.pcs --jumps build/pcs/challenger.jumps > /dev/null & \
	$(RUN) 60000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/volume_buttons.txt --pcs build/pcs/volume_buttons.pcs --jumps build/pcs/volume_buttons.jumps > /dev/null & \
	$(RUN) 60000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/system_report.txt --poke $$(cat tools/inputs/system_report.pokes) --pcs build/pcs/system_report.pcs --jumps build/pcs/system_report.jumps > /dev/null & \
	$(RUN) 120000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/random_select_2on2.txt --pcs build/pcs/random_select_2on2.pcs --jumps build/pcs/random_select_2on2.jumps > /dev/null & \
	$(RUN) 330000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/continue.txt --pcs build/pcs/continue.pcs --jumps build/pcs/continue.jumps > /dev/null & \
	$(RUN) 80000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/picker_locked.txt --pcs build/pcs/picker_locked.pcs --jumps build/pcs/picker_locked.jumps > /dev/null & \
	$(RUN) 60000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/coin_bill.txt --pcs build/pcs/coin_bill.pcs --jumps build/pcs/coin_bill.jumps > /dev/null & \
	$(RUN) 400000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/two_on_two_double_ko.txt --poke $$(cat tools/inputs/two_on_two_double_ko.pokes) --pcs build/pcs/two_on_two_double_ko.pcs --jumps build/pcs/two_on_two_double_ko.jumps > /dev/null & \
	$(RUN) 450000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/tournament_ko.txt --poke $$(cat tools/inputs/tournament_ko.pokes) --pcs build/pcs/tournament_ko.pcs --jumps build/pcs/tournament_ko.jumps > /dev/null & \
	$(RUN) 420000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/game_over_unlocked.txt --poke $$(cat tools/inputs/game_over_unlocked.pokes) --pcs build/pcs/game_over_unlocked.pcs --jumps build/pcs/game_over_unlocked.jumps > /dev/null & \
	for k in mileena ermac classic_subzero; do \
		$(RUN) 500000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/kode_entry_$$k.txt \
			--pcs build/pcs/kode_entry_$$k.pcs --jumps build/pcs/kode_entry_$$k.jumps > /dev/null & \
	done; \
	for k in 4 5 5_letters 5_rubout 6 7 9 10; do \
		$(RUN) 300000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/ejb_menu_$$k.txt \
			--pcs build/pcs/ejb_menu_$$k.pcs --jumps build/pcs/ejb_menu_$$k.jumps > /dev/null & \
	done; \
	for k in 0 1 2 2_pages 3 4 5 6 7 8; do \
		$(RUN) 90000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/test_menu_$$k.txt \
			--pcs build/pcs/test_menu_$$k.pcs --jumps build/pcs/test_menu_$$k.jumps > /dev/null & \
	done; \
	for k in 0 1 2 3 4 5 6; do \
		$(RUN) 120000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/test_util_$$k.txt \
			--pcs build/pcs/test_util_$$k.pcs --jumps build/pcs/test_util_$$k.jumps > /dev/null & \
	done; \
	for k in 1 2 3 4 5; do \
		$(RUN) 90000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/test_adjust_$$k.txt \
			--pcs build/pcs/test_adjust_$$k.pcs --jumps build/pcs/test_adjust_$$k.jumps > /dev/null & \
	done; \
	for k in 3_1 4_1 4_2 4_3 4_4; do \
		$(RUN) 200000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/diag_sub_$$k.txt \
			--pcs build/pcs/diag_sub_$$k.pcs --jumps build/pcs/diag_sub_$$k.jumps > /dev/null & \
	done; \
	for k in 1 2 3 4 5; do \
		$(RUN) 200000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/diag_menu_$$k.txt \
			--pcs build/pcs/diag_menu_$$k.pcs --jumps build/pcs/diag_menu_$$k.jumps > /dev/null & \
	done; \
	for f in tools/inputs/moves/*.txt; do k=$$(basename $$f .txt); \
		$(RUN) 300000000 $(DEV) --cmos build/mame/cmos.bin --inputs $$f --poke $$(cat $${f%.txt}.pokes) \
			--pcs build/pcs/moves_$$k.pcs --jumps build/pcs/moves_$$k.jumps > /dev/null & \
	done; \
	wait

# Do every selectable fighter's special moves against an idle P2 and report the
# Merge the per-run --pcs/--jumps of directory $(1) into build/pcs/$(2).{pcs,jumps}
# (flow.py reads build/pcs like make pcs's traces; jump counts are summed).
define merge_traces
	mkdir -p build/pcs
	sort -u $(1)/??_??.pcs > build/pcs/$(2).pcs
	cat $(1)/??_??.jumps | awk '{c[$$1" "$$2] += $$3} END {for (k in c) print k, c[k]}' | sort > build/pcs/$(2).jumps
	rm -f $(1)/??_??.pcs $(1)/??_??.jumps
endef

# attack ids and damage (tools/specials.py; one fight per move, ~5 minutes on 8 cores).
# The hidden fighters' unlock flags are set after the pick (Shang Tsung's morphs into them); Mileena,
# Ermac and classic Sub-Zero's own scripts set them before the picker moves (NN_MM.pokes).
SPECIALS = build/specials
specials: interp build/umk3_l12.moves.txt build/mame/cmos.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	python3 -I tools/specials.py build/umk3_l12.moves.txt $(SPECIALS)
	for m in $(SPECIALS)/??_??.moves; do \
		echo "$(RUN) 150800000 $(DEV) --cmos build/mame/cmos.bin --inputs $${m%.moves}.txt --poke $$(cat $${m%.moves}.pokes) --at FFAFF400,FFAFF210,FFAFF3C0,FFB000B0,$$(awk '{print $$2}' $$m) --pcs $${m%.moves}.pcs --jumps $${m%.moves}.jumps > $${m%.moves}.log 2>&1"; \
	done | xargs -P8 -I{} sh -c '{}'
	python3 -I tools/specials.py report $(SPECIALS) > build/umk3_l12.specials.txt
	$(call merge_traces,$(SPECIALS),specials)

# make specials' scripts again with P2 holding block from 2590 and P1 walking in for 70 frames first (tools/move_script.py block):
# the specials' blocked branches. Needs make specials' scripts. ~5 minutes on 8 cores.
SPECIALS_BL = build/specials_bl
specials_blocked: interp build/mame/cmos.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	mkdir -p $(SPECIALS_BL)
	for m in $(SPECIALS)/??_??.moves; do k=$$(basename $$m .moves); \
		python3 -I tools/move_script.py block $$k $$k 70 $(SPECIALS_BL); \
		echo "$(RUN) 150800000 $(DEV) --cmos build/mame/cmos.bin --inputs $(SPECIALS_BL)/$$k.txt --poke $$(cat $(SPECIALS_BL)/$$k.pokes) --pcs $(SPECIALS_BL)/$$k.pcs --jumps $(SPECIALS_BL)/$$k.jumps > $(SPECIALS_BL)/$$k.log 2>&1"; \
	done | xargs -P8 -I{} sh -c '{}'
	$(call merge_traces,$(SPECIALS_BL),specials_blocked)

# Every kombo string tools/kombos.py lists, played against an idle P2 (tools/kombo_runs.py:
# the press times found step by step from the hits; build/kombo/report.txt gives the
# hits per string). ~40 minutes on 8 cores (session 82).
KOMBO = build/kombo
kombo_runs: interp build/umk3_l12.kombos.txt build/mame/cmos.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	python3 -I tools/kombo_runs.py build/umk3_l12.kombos.txt $(KOMBO)
	mkdir -p build/pcs
	sort -u $(KOMBO)/*.pcs > build/pcs/kombo_runs.pcs
	cat $(KOMBO)/*.jumps | awk '{c[$$1" "$$2] += $$3} END {for (k in c) print k, c[k]}' | sort > build/pcs/kombo_runs.jumps

# Finishers (fatalities, stage fatalities, animalities, friendships, babalities):
# one run each that wins two rounds by poking P2's health (animalities: three, with a
# mercy in between), then does the move in the finish-him phase at the pre-check's distance (tools/specials.py finishers).
# The scripted fights are on stage 0Ch (Scorpion's Lair); st_00 / st_07 / st_0A rerun Kano's stage
# fatality (00_03) with the stage poked at frame 1000 to the Subway, the Bell Tower and The Pit 3.
FINISHERS = build/finishers
finishers: interp build/umk3_l12.moves.txt build/umk3_l12.flow.asm build/mame/cmos.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	python3 -I tools/specials.py finishers build/umk3_l12.moves.txt build/umk3_l12.flow.asm $(FINISHERS)
	for m in $(FINISHERS)/??_??.moves; do \
		b=$${m%.moves}; \
		echo "$(RUN) $$(awk '{print ($$1 > 4000 ? 250000000 : 200000000)}' $$m) $(DEV) --cmos build/mame/cmos.bin --inputs $$b.txt --poke $$(cat $$b.pokes) --watch 1060960 --at $$(awk '{print $$2","$$3}' $$m | sed 's/,-//'),FF9F2060,FF9F2190 --pcs $$b.pcs --jumps $$b.jumps > $$b.log 2>&1"; \
	done | xargs -P8 -I{} sh -c '{}'
	python3 -I tools/specials.py freport $(FINISHERS) > build/umk3_l12.finishers.txt
	for s in 00 07 0A; do \
		$(RUN) 200000000 $(DEV) --cmos build/mame/cmos.bin --inputs $(FINISHERS)/00_03.txt \
			--poke $$(cat $(FINISHERS)/00_03.pokes),1062260=$$s@1000 \
			--pcs $(FINISHERS)/st_$$s.pcs --jumps $(FINISHERS)/st_$$s.jumps > $(FINISHERS)/st_$$s.log 2>&1 & \
	done; wait
	$(call merge_traces,$(FINISHERS),finishers)

# The treasures of Shao Kahn after the tournament (all 0Bh unlocked): one run per treasure
# 1-0Bh (0, the ending, is in make pcs). tools/inputs/tournament.txt up to frame 14100 (its
# right+HP hold leaves the cursor on treasure 3), then left/right presses every 40 frames to
# treasure N, and HP. ~10 minutes on 8 cores. tr_12-18: the demos only treasure 4's random prize
# picks (fatality_demo_4-6, animality_demo_1-3) or never picks (babality_demo): the game flow
# process (106DF80) sent to each at 14450 on the treasures screen (tools/proc_jump.py --ja).
TREASURES = build/treasures
treasures: interp build/mame/cmos.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	mkdir -p $(TREASURES)
	for n in 1 2 3 4 5 6 7 8 9 10 11; do \
		f=$(TREASURES)/tr_$$(printf %02d $$n).txt; \
		awk -v n=$$n '/^#/ || $$1+0 <= 14100 {print; next} END { \
			k = n - 3; t = 14400; b = k < 0 ? "FFFB" : "FFF7"; if (k < 0) k = -k; \
			for (i = 0; i < k; i++) {print t, b, "FFFF FFFF"; print t+10, "FFFF FFFF FFFF"; t += 40} \
			print t+60, "FFEF FFFF FFFF"; print t+70, "FFFF FFFF FFFF"}' tools/inputs/tournament.txt > $$f; \
		echo "$(RUN) 1200000000 $(DEV) --cmos build/mame/cmos.bin --inputs $$f --watch 1060960 --pcs $${f%.txt}.pcs --jumps $${f%.txt}.jumps > $${f%.txt}.log 2>&1"; \
	done | xargs -P8 -I{} sh -c '{}'
	awk '/^#/ || $$1+0 <= 14100' $(TREASURES)/tr_04.txt > $(TREASURES)/demo_base.txt
	for d in FF971770:12 FF971820:13 FF9718D0:14 FF971980:15 FF971A30:16 FF971AD0:17 FF971B70:18; do \
		echo "$(RUN) 1500000000 $(DEV) --cmos build/mame/cmos.bin --inputs $(TREASURES)/demo_base.txt --poke $$(python3 tools/proc_jump.py --ja 106DF80 $${d%%:*} 14450) --pcs $(TREASURES)/tr_$${d##*:}.pcs --jumps $(TREASURES)/tr_$${d##*:}.jumps > $(TREASURES)/tr_$${d##*:}.log 2>&1"; \
	done | xargs -P7 -I{} sh -c '{}'
	$(call merge_traces,$(TREASURES),treasures)

# The CPU's answers to the specials (cpu_react's cpu_vs_* handlers): each make specials
# move, as a 1 player game against the CPU, done 12 times 80 frames apart from 2480
# (tools/move_script.py repeat1p), 200M instructions each; each fighter's first two
# specials also against a CPU Motaro and Kahn (p2_char 10615E0 poked to 18h / 19h at
# 2381, after the game sets it at 2380); and each again against a cpu_skill 9 CPU
# (1062270 poked every 300 frames: cpu_answer_pick's roll passes more often, session 79).
# ~20 minutes. Needs make specials' scripts.
CPUVS = build/cpuvs
cpuvs: interp build/mame/cmos.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	mkdir -p $(CPUVS)
	for m in $(SPECIALS)/??_??.moves; do \
		b=$$(basename $$m .moves); python3 -I tools/move_script.py repeat1p $$b $$b 2480 80 12 $(CPUVS); \
		echo "$(RUN) 200000000 $(DEV) --cmos build/mame/cmos.bin --inputs $(CPUVS)/$$b.txt --poke $$(cat $(CPUVS)/$$b.pokes) --watch 106D390 --pcs $(CPUVS)/$$b.pcs --jumps $(CPUVS)/$$b.jumps > $(CPUVS)/$$b.log 2>&1"; \
		case $$b in ??_00|??_01) for boss in 18 19; do \
			d=$(CPUVS)/boss$$boss; python3 -I tools/move_script.py repeat1p $$b $$b 2480 80 12 $$d; \
			l=7A10; [ $$boss = 18 ] && l=7A00; \
			echo "$$(cat $(SPECIALS)/$$b.pokes),10622B0=$$l@2100,10622C0=FFA8@2100" > $$d/$$b.pokes; \
			echo "$(RUN) 200000000 $(DEV) --cmos build/mame/cmos.bin --inputs $$d/$$b.txt --poke $$(cat $$d/$$b.pokes) --watch 106D390 --pcs $$d/$$b.pcs --jumps $$d/$$b.jumps > $$d/$$b.log 2>&1"; \
		done;; esac; \
		d=$(CPUVS)/skill9; mkdir -p $$d; cp $(CPUVS)/$$b.txt $$d/; \
		echo "$$(cat $(CPUVS)/$$b.pokes),$$(seq 2450 300 5999 | sed 's/.*/1062270=9@&/' | paste -sd,)" > $$d/$$b.pokes; \
		echo "$(RUN) 200000000 $(DEV) --cmos build/mame/cmos.bin --inputs $$d/$$b.txt --poke $$(cat $$d/$$b.pokes) --pcs $$d/$$b.pcs --jumps $$d/$$b.jumps > $$d/$$b.log 2>&1"; \
	done | xargs -P8 -I{} sh -c '{}'
	$(call merge_traces,$(CPUVS),cpuvs)
	$(call merge_traces,$(CPUVS)/skill9,cpuvs_skill9)
	$(call merge_traces,$(CPUVS)/boss18,cpuvs_motaro)
	$(call merge_traces,$(CPUVS)/boss19,cpuvs_kahn)

# Random-input 1 player games (tools/random_play.py: P1's health kept full, 20000 frames,
# 700M instructions each) for every make specials fighter (seed 1) and two more (seed 2),
# 6 against a CPU Motaro / Kahn (--boss, 12000 frames, 420M), 6 against a cpu_skill 9 CPU
# (--skill 9) and Liu Kang against a skill 9 CPU of each fighter 00-17h (--boss: p2_char),
# merged into build/pcs/random.{pcs,jumps}. ~15 minutes on 8 cores (session 79).
RANDOM = build/rand
random: interp build/mame/cmos.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	mkdir -p $(RANDOM)
	{ for bs in $$(ls $(SPECIALS)/??_00.txt | sed 's#.*/\(..\)_00.txt#\1_00:1#') 00_00:2 03_00:2; do \
		b=$${bs%:*}; s=$${bs#*:}; k=rand_$${b}_$$s; python3 -I tools/random_play.py $$b $$s 20000 $(RANDOM); \
		echo "$(RUN) 700000000 $(DEV) --cmos build/mame/cmos.bin --inputs $(RANDOM)/$$k.txt --poke $$(cat $(RANDOM)/$$k.pokes) --pcs $(RANDOM)/$$k.pcs --jumps $(RANDOM)/$$k.jumps > $(RANDOM)/$$k.log 2>&1"; \
	done; \
	for bb in 05_00:3:18 0D_00:3:19 09_00:3:18 0F_00:3:19 02_00:3:19 0A_00:3:18; do \
		b=$${bb%%:*}; r=$${bb#*:}; s=$${r%:*}; boss=$${r#*:}; k=rand_$${b}_$${s}_boss$$boss; \
		python3 -I tools/random_play.py $$b $$s 12000 $(RANDOM) --boss $$boss; \
		echo "$(RUN) 420000000 $(DEV) --cmos build/mame/cmos.bin --inputs $(RANDOM)/$$k.txt --poke $$(cat $(RANDOM)/$$k.pokes) --pcs $(RANDOM)/$$k.pcs --jumps $(RANDOM)/$$k.jumps > $(RANDOM)/$$k.log 2>&1"; \
	done; \
	for b in 00_00 04_00 06_00 08_00 0C_00 0F_00; do \
		k=rand_$${b}_5_skill9; python3 -I tools/random_play.py $$b 5 20000 $(RANDOM) --skill 9; \
		echo "$(RUN) 700000000 $(DEV) --cmos build/mame/cmos.bin --inputs $(RANDOM)/$$k.txt --poke $$(cat $(RANDOM)/$$k.pokes) --pcs $(RANDOM)/$$k.pcs --jumps $(RANDOM)/$$k.jumps > $(RANDOM)/$$k.log 2>&1"; \
	done; \
	for c in $$(seq 0 23); do \
		c=$$(printf "%02X" $$c); k=rand_0D_00_11_boss$${c}_skill9; python3 -I tools/random_play.py 0D_00 11 12000 $(RANDOM) --boss $$c --skill 9; \
		echo "$(RUN) 420000000 $(DEV) --cmos build/mame/cmos.bin --inputs $(RANDOM)/$$k.txt --poke $$(cat $(RANDOM)/$$k.pokes) --pcs $(RANDOM)/$$k.pcs --jumps $(RANDOM)/$$k.jumps > $(RANDOM)/$$k.log 2>&1"; \
	done; } | xargs -P8 -I{} sh -c '{}'
	sort -u $(RANDOM)/rand_*.pcs > build/pcs/random.pcs
	cat $(RANDOM)/rand_*.jumps | awk '{c[$$1" "$$2] += $$3} END {for (k in c) print k, c[k]}' | sort > build/pcs/random.jumps

# The VS-screen kombat kodes (tools/kodes.py reads the 48 from the ROM): one run each of
# tools/inputs/two_player_normals.txt with the kode's six digits poked while the VS screen
# is up, and P2's health poked to 1 at 2700 so that P1 wins round 1 (the "winner battles"
# kodes need a winner), 400M instructions. ~10 minutes on 8 cores.
KODES = build/kodes
kodes: interp build/umk3_l12_prog.bin build/mame/cmos.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	mkdir -p $(KODES)
	python3 -I tools/kodes.py build/umk3_l12_prog.bin > $(KODES)/kodes.txt
	while read i code handler pokes; do \
		echo "$(RUN) 400000000 $(DEV) --cmos build/mame/cmos.bin --inputs tools/inputs/two_player_normals.txt --poke $$pokes,1061610=1@2700 --watch 1060960,1062AF0 --pcs $(KODES)/kd_$$i.pcs --jumps $(KODES)/kd_$$i.jumps > $(KODES)/kd_$$i.log 2>&1"; \
	done < $(KODES)/kodes.txt | xargs -P8 -I{} sh -c '{}'
	$(call merge_traces,$(KODES),kodes)

# Play in a window (keys: rust/umk3/src/play.rs). CMOS (credits, settings, high
# scores) persists in build/play_cmos.bin; the first session starts from the
# factory CMOS that cpucompare saves, if there is one (delete play_cmos.bin to reset).
play: interp build/umk3_l12_prog.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	target/release/umk3 play build/umk3_l12_prog.bin --gfx build/umk3_l12_gfx.bin --snd build/umk3_snd.bin --pic build/umk3_pic.bin \
		--nvram build/play_cmos.bin $(if $(wildcard build/mame/cmos.bin),--cmos build/mame/cmos.bin) $(ARGS)

# Recompiled main-CPU code (rust/recomp): generate build/recomp/ from the ROM
# and the flow listing, then rebuild; `umk3 run ... --recomp` uses it.
# The output is derived from the ROM and stays in build/.
recomp: build/umk3_l12_prog.bin build/umk3_l12.flow.asm
	cargo build --release -p recomp
	target/release/recomp build/umk3_l12_prog.bin build/umk3_l12.flow.asm build/umk3_l12.table.tsv build/recomp
	cargo build --release

# Recompiled sound-CPU code (rust/umk3/src/dcs/adsp_recomp.rs): the DCS
# program lives in RAM, so its code is found by a run (interpreted, with the
# input script for in-game sound) that writes build/adsp_recomp/blocks.rs
# at exit; then rebuild. `--recomp` uses it with the main CPU's.
ADSPGEN_INPUTS ?= build/inp/coin_start.txt
adsprecomp: interp build/umk3_l12_prog.bin build/umk3_l12_gfx.bin build/umk3_snd.bin build/umk3_pic.bin
	UMK3_ADSPGEN=build/adsp_recomp target/release/umk3 run build/umk3_l12_prog.bin 130000000 --gfx build/umk3_l12_gfx.bin \
		--snd build/umk3_snd.bin --pic build/umk3_pic.bin $(if $(wildcard $(ADSPGEN_INPUTS)),--inputs $(ADSPGEN_INPUTS)) >/dev/null
	cargo build --release

build:
	mkdir -p build

clean:
	rm -rf build

.PHONY: all clean coverage tracetools tracecheck interp cpucompare play recomp adsprecomp moves attacks kombos pcs specials specials_blocked kombo_runs finishers treasures kodes cpuvs random
