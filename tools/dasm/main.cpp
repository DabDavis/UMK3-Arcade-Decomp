// tms34010-dasm: linear-sweep disassembler for a TMS34010 ROM image.
// Usage: tms34010-dasm IMAGE [START [END]] [--base BITADDR] [--table]
//   Addresses are TMS34010 bit addresses in hex (e.g. FF8178E0).
//   Defaults: base FF800000, whole image.
//   --table: decode at EVERY word address (not a sweep) and print
//            "ADDR<TAB>LENBITS<TAB>FLAGS<TAB>TEXT" for tools/flow.py.
#include "emu.h"
#include "34010dsm.h"
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iostream>
#include <sstream>
#include <vector>

int main(int argc, char **argv) {
	if (argc < 2) { std::cerr << "usage: " << argv[0] << " IMAGE [START [END]] [--base BITADDR]\n"; return 1; }
	offs_t base = 0xFF800000;
	bool table = false;
	std::vector<const char *> pos_args;
	for (int i = 1; i < argc; i++) {
		if (!std::strcmp(argv[i], "--table")) table = true;
		else if (!std::strcmp(argv[i], "--base") && i + 1 < argc) base = std::strtoul(argv[++i], nullptr, 16);
		else pos_args.push_back(argv[i]);
	}
	std::ifstream f(pos_args[0], std::ios::binary);
	if (!f) { std::cerr << "cannot open " << pos_args[0] << "\n"; return 1; }
	std::vector<u8> img((std::istreambuf_iterator<char>(f)), {});
	uint64_t end_excl = uint64_t(base) + uint64_t(img.size()) * 8;
	uint64_t pc = pos_args.size() > 1 ? std::strtoul(pos_args[1], nullptr, 16) : base;
	uint64_t end = pos_args.size() > 2 ? std::strtoul(pos_args[2], nullptr, 16) : end_excl;
	if (end > end_excl) end = end_excl;

	util::disasm_interface::data_buffer buf(img.data(), img.size(), base);
	tms34010_disassembler d(false);
	while (pc < end) {
		std::ostringstream text;
		offs_t r = d.disassemble(text, offs_t(pc), buf, buf);
		offs_t len = r & util::disasm_interface::LENGTHMASK;
		if (len == 0) len = 16;
		if (table) {
			std::printf("%08X\t%u\t%08X\t%s\n", unsigned(pc), unsigned(len), unsigned(r & ~util::disasm_interface::LENGTHMASK), text.str().c_str());
			pc += 16;
			continue;
		}
		char hdr[64];
		std::snprintf(hdr, sizeof hdr, "%08X: ", unsigned(pc));
		std::string words;
		for (offs_t w = 0; w < len && w < 6 * 16; w += 16) {
			char wb[8]; std::snprintf(wb, sizeof wb, "%04X ", buf.r16(offs_t(pc + w))); words += wb;
		}
		words.resize(26, ' ');
		std::cout << hdr << words << text.str() << '\n';
		pc += len;
	}
	return 0;
}
