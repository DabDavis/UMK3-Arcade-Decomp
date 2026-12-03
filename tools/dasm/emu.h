// Minimal stand-in for MAME's emu.h, just enough to build 34010dsm.cpp alone.
#pragma once
#include <cstdint>
#include <cstdio>
#include <ostream>
#include <string>

using u8 = uint8_t; using u16 = uint16_t; using u32 = uint32_t; using u64 = uint64_t;
using s8 = int8_t; using s16 = int16_t; using s32 = int32_t;
using offs_t = uint32_t;

namespace util {
template <typename... Args>
void stream_format(std::ostream &s, const char *fmt, Args... args) {
	char buf[256];
	std::snprintf(buf, sizeof buf, fmt, args...);
	s << buf;
}

class disasm_interface {
public:
	// Reads from a ROM image mapped at a bit address; pos is a bit address.
	class data_buffer {
	public:
		data_buffer(const u8 *data, size_t size, offs_t base) : m_data(data), m_size(size), m_base(base) {}
		u8 b(offs_t pos) const {
			size_t off = (offs_t)(pos - m_base) >> 3;
			return off < m_size ? m_data[off] : 0;
		}
		u16 r16(offs_t pos) const { return b(pos) | (b(pos + 8) << 8); }
		u32 r32(offs_t pos) const { return r16(pos) | (u32(r16(pos + 16)) << 16); }
	private:
		const u8 *m_data; size_t m_size; offs_t m_base;
	};

	enum : u32 {
		LENGTHMASK = 0x0fffffff, STEP_COND = 0x10000000, STEP_OVER = 0x20000000,
		STEP_OUT = 0x40000000, SUPPORTED = 0x80000000,
	};
	virtual ~disasm_interface() = default;
	virtual u32 opcode_alignment() const = 0;
	virtual offs_t disassemble(std::ostream &stream, offs_t pc, const data_buffer &opcodes, const data_buffer &params) = 0;
};
}
