// pcset: collect the unique program counters from a MAME debugger trace.
// Reads trace lines ("FF8178E0: DINT") on stdin, ignores everything else,
// merges with OUT if it exists, and writes OUT as sorted hex addresses.
// Usage: pcset OUT < trace
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <set>
#include <vector>
#include <cstdint>

static int hexval(char c) {
	if (c >= '0' && c <= '9') return c - '0';
	if (c >= 'A' && c <= 'F') return c - 'A' + 10;
	if (c >= 'a' && c <= 'f') return c - 'a' + 10;
	return -1;
}

int main(int argc, char **argv) {
	if (argc != 2) { std::fprintf(stderr, "usage: pcset OUT < trace\n"); return 1; }
	// Program ROM (FF800000-FFFFFFFF, 16-bit steps) as a bitmap; anything else in a set.
	std::vector<uint8_t> rom(0x800000 / 16 / 8, 0);
	std::set<uint32_t> other;
	auto add = [&](uint32_t pc) {
		if (pc >= 0xFF800000u) { uint32_t i = (pc - 0xFF800000u) >> 4; rom[i >> 3] |= 1 << (i & 7); }
		else other.insert(pc);
	};
	if (FILE *f = std::fopen(argv[1], "r")) {
		char line[64];
		while (std::fgets(line, sizeof line, f)) add(std::strtoul(line, nullptr, 16));
		std::fclose(f);
	}
	static char buf[1 << 16];
	unsigned long long lines = 0;
	while (std::fgets(buf, sizeof buf, stdin)) {
		uint32_t pc = 0; int i = 0;
		for (; i < 8; i++) { int v = hexval(buf[i]); if (v < 0) break; pc = pc << 4 | v; }
		if (i == 8 && buf[8] == ':') { add(pc); lines++; }
	}
	FILE *o = std::fopen(argv[1], "w");
	if (!o) { std::perror(argv[1]); return 1; }
	size_t n = 0;
	for (uint32_t pc : other) { std::fprintf(o, "%08X\n", pc); n++; }
	for (uint32_t i = 0; i < rom.size() * 8; i++)
		if (rom[i >> 3] >> (i & 7) & 1) { std::fprintf(o, "%08X\n", 0xFF800000u + (i << 4)); n++; }
	std::fclose(o);
	std::fprintf(stderr, "pcset: %llu trace lines, %zu unique PCs (%zu outside ROM) in %s\n", lines, n, other.size(), argv[1]);
	return 0;
}
