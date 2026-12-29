//! Technical notes on the legacy machine families.

use ada_domain::MachineFamily;

pub(crate) struct MachineNote {
    pub cpu: &'static str,
    pub memory: &'static str,
    pub peripherals: &'static str,
    pub traps: &'static str,
    pub reference: &'static str,
}

const NES: MachineNote = MachineNote {
    cpu: "MOS 6502 (Ricoh 2A03: the 6502 core with decimal mode disabled). 8-bit accumulator A, index X and Y, stack pointer S, status P, 16-bit PC. 56 official opcodes with 13 addressing modes, plus the common undocumented ones. Zero page ($00-$FF) is the fast RAM; the stack is a fixed page at $0100 and wraps. Instructions carry no alignment and no length prefix: decoding is sequential from the entry point.",
    memory: "64 KB address space: $0000-$07FF 2 KB RAM mirrored four times, $2000-$3FFF PPU registers mirrored every 8 bytes, $4000-$4017 APU and joypads, $6000-$7FFF cartridge RAM when present, $8000-$FFFF 32 KB cartridge window switched by the mapper. NMI vector at $FFFA, RESET at $FFFC, IRQ/BRK at $FFFE.",
    peripherals: "PPU (2C02): $2000 control, $2001 mask, $2002 status with vblank and sprite-0 hit, $2003/$2004 OAM, $2005/$2006 scroll and address, $2007 data. A mapper (MMC1, MMC3, MMC5, UxROM, CNROM, AxROM, VRC) switches banks and may count scanlines. APU: two pulse channels, triangle, noise, DMC. Controllers are read by strobing $4016 and shifting eight bits from $4016/$4017.",
    traps: "The sprite-0 hit and the vblank flag are polled by game loops: a PPU that never latches them hangs the game. MMC3's scanline IRQ is not optional, many games split the screen with it. Reading $2007 during rendering changes the address; honour the increment from $2000 bit 2. A 6502 emulator or translator must model the wrap of the zero page and the stack, or pointers silently read the wrong page.",
    reference: "The NESdev wiki (wiki.nesdev.org) documents every register, mapper and cartridge header field; the header is 16 bytes: PRG and CHR size in 16 KB and 8 KB units, flags 6 and 7 carry the mapper number and mirroring.",
};

const SNES: MachineNote = MachineNote {
    cpu: "WDC 65C816: a 16-bit extension of the 6502, with A, X and Y switchable between 8 and 16 bits through the M and X flags of P. 24-bit address space, direct page, stack relative addressing and a data bank register. The width of the registers changes the encoding of the very next instruction, so a translator must track M and X exactly.",
    memory: "Banks of 64 KB. $00-$3F and $80-$BF reach the system area: $2100-$21FF PPU, $2140-$217F APU ports, $2180-$2183 WRAM, $4200-$421F CPU registers, $4300-$437F DMA. $7E-$7F is 128 KB of WRAM. LoROM maps cartridge banks at $80-$FF:$8000, HiROM at $C0-$FF:$0000.",
    peripherals: "PPU with 15-bit colour, 8 background modes, HDMA for per-scanline effects, and a multiplication and division unit. SPC700 sound CPU with its own 64 KB and the DSP, fed through four port registers. Controllers are read through $4016/$4017 with a 16-bit shift.",
    traps: "Ignoring the M and X flags desynchronises the instruction stream immediately. HDMA and the NMI/IRQ timing gate raster effects. A plain 6502 decoder will not do: the 65816 adds long addressing, block moves and the emulation mode.",
    reference: "The Super Famicom development manual and the SNESdev wiki describe the memory map and the PPU registers.",
};

const GENESIS: MachineNote = MachineNote {
    cpu: "Motorola 68000 at 7.67 MHz plus a Z80 for sound. The 68k has eight 32-bit data and eight address registers, a 16-bit data bus with word-aligned accesses, and a user and a supervisor mode. Instructions are word-prefixed and variable length.",
    memory: "24-bit address space. Cartridge ROM at $000000, RAM at $FF0000, Z80 RAM at $A00000, the YM2612 at $A04000, the PSG at $C00011. The VDP answers at $C00000 (data) and $C00004 (control).",
    peripherals: "VDP with planes A and B, a window plane and 80 sprites, DMA from the 68k and VRAM fill and copy, and an HBlank interrupt used for raster effects. YM2612 FM with six channels and a DAC, SN76489 PSG, and a Z80 that runs the sound driver from a mailbox.",
    traps: "Byte writes to VDP registers are misread if the port is decoded by address alone; DMA length and source live in registers 19 to 23. The 68k interrupt mask in SR decides what runs when. A sound driver that never sees its mailbox leaves the 68k spinning in the VBlank.",
    reference: "The Genesis Software Manual and the plutiedev register reference cover the VDP and the YM2612.",
};

const GAMEBOY: MachineNote = MachineNote {
    cpu: "Sharp LR35902: a 6502-like design with the 8080's register names. A, F, B, C, D, E, H, L, SP and PC, 8-bit, with a small set of 16-bit operations. The instruction set is not the 6502's: opcode values differ even where the mnemonic matches.",
    memory: "$0000-$7FFF cartridge ROM with MBC banking, $8000-$9FFF VRAM, $A000-$BFFF cartridge RAM, $C000-$DFFF WRAM, $E000-$FDFF echo, $FE00-$FE9F OAM, $FF00-$FF7F hardware registers, $FF80-$FFFE high RAM, and the interrupt vectors at $FF00-$FF7F. The boot ROM draws the Nintendo logo and checks its checksum.",
    peripherals: "PPU with 8x8 and 8x16 sprites, two tile maps, a window layer and a scanline-based STAT interrupt. Timer, DMA, and the joypad register at $FF00 which selects a column of four buttons.",
    traps: "MBC banking is not the NES's: the MBC1, MBC2, MBC3 and MBC5 each write banks by writing to ROM addresses, and getting the write decode wrong corrupts the whole address space. The LCD STAT and VBlank interrupts gate the game loop.",
    reference: "The Pan Docs (gbdev.io/pandocs) are the complete register and opcode reference.",
};

const GBA: MachineNote = MachineNote {
    cpu: "ARM7TDMI with two instruction sets, ARM (32-bit) and Thumb (16-bit), switched by the T bit in CPSR; plus a Sharp SM83 for Game Boy compatibility. The instruction set, the pipeline and the condition codes are all part of the model.",
    memory: "Cartridge ROM at $08000000 with wait states, 256 KB of EWRAM at $02000000, 32 KB of IWRAM at $03000000, the palette at $05000000, VRAM at $06000000, OAM at $07000000, and the I/O block at $04000000.",
    peripherals: "PPU with four background layers, 128 sprites, affine transforms and the DISPCNT, DISPSTAT and VCOUNT registers; four DMA channels; two timers used for sound; the SOUNDCNT and the four PSG-like channels plus two direct-sound FIFOs; the keypad register at $04000130.",
    traps: "Thumb and ARM share address space and switch constantly; a decoder that assumes one mode will misread the next instruction. The BIOS call mechanism via SWI and the open-bus reads are both easy to miss.",
    reference: "GBATEK (problemkaputt.de/gbatek.htm) documents the registers, the CPU and the cartridge header.",
};

const N64: MachineNote = MachineNote {
    cpu: "MIPS R4300i, a 64-bit MIPS III core. The RSP is a second, vector-oriented MIPS core and the RDP is the rasteriser; the graphics microcode that runs on the RSP is part of the game's logic, not a fixed function.",
    memory: "4 MB of RDRAM with expansion packs up to 8 MB, mapped through the RCP's register block at $A0000000. The cartridge is addressed in the $10000000 region; the boot code copies from it into RDRAM.",
    peripherals: "VI for video timing, AI for audio DMA, PI for the cartridge, SI for controllers, and the RDP for rasterisation. Controller input is read through the SI with a PIF handshake, not a memory-mapped register.",
    traps: "The RDP is not a simple buffer: games build display lists that the RSP microcode interprets. Ignoring the RSP microcode loses most of the rendering. Timing of the VI interrupt drives the frame.",
    reference: "The n64brew wiki documents the memory map, the RCP and the PIF protocol.",
};

const M68000: MachineNote = MachineNote {
    cpu: "Motorola 68000: eight 32-bit data registers, eight address registers, a 16-bit status register with condition codes, supervisor and user modes, and a 24-bit address bus. Instructions are word-aligned and variable length, and many have byte, word and long forms.",
    memory: "A flat 24-bit address space with the vector table at $000000. Interrupts are vectored through that table; the stack pointer is A7, separate in supervisor and user mode.",
    peripherals: "Whatever the board carries. The important half for a recompilation is the interrupt controller and the timers, because the game's frame is driven from a timer or a vertical blank.",
    traps: "Byte and word writes preserve the untranslated upper half of a data register; sign extension, the carry of a 32-bit add and the conditions of a DBcc are the usual translation bugs. A translated call that ignores the supervisor bit desynchronises the interrupt mask.",
    reference: "The M68000 Programmer's Reference Manual lists every instruction and its condition codes.",
};

const X86: MachineNote = MachineNote {
    cpu: "x86-64 or IA-32. Variable-length instructions with prefixes, a flags register that most instructions write partially, and a memory model with segment registers that only matter in legacy code.",
    memory: "Virtual address space with page tables. A binary is mapped at its preferred base and relocations are applied at load; the stack and the heap are separate regions.",
    peripherals: "System calls, the runtime linker and the OS ABI. The calling convention decides which registers carry arguments, and the stack alignment at a call is part of it.",
    traps: "Partial flag writes, the difference between a sign and a zero extension, and the calling convention at every boundary. A translated indirect jump needs a table of targets.",
    reference: "The Intel Software Developer's Manual and the System V ABI for the platform.",
};

const ARM: MachineNote = MachineNote {
    cpu: "ARM and Thumb instruction sets, with condition codes on almost every instruction in A32. Registers r0-r15, with r13 as the stack pointer, r14 the link register and r15 the program counter.",
    memory: "A flat address space with the code, data and stack regions the loader sets up. Position independence and the literal pools embedded in the code are common.",
    peripherals: "The platform ABI and its system calls, plus whatever hardware the target talks to through memory-mapped registers.",
    traps: "The program counter is visible and reads as the current instruction plus a fixed offset; code that uses it as data breaks a naive translation. Thumb and ARM switching is common.",
    reference: "The Arm Architecture Reference Manual.",
};

const DOTNET: MachineNote = MachineNote {
    cpu: "The Common Language Infrastructure: CIL bytecode over a stack machine, with a metadata model for types, methods and fields. The JIT or an ahead-of-time compiler turns it into native code.",
    memory: "Managed: the garbage collector owns the heap, references are traced, and value types and reference types behave differently under assignment.",
    peripherals: "The base class library and the platform. An assembly may carry native code and mixed-mode methods, which are a separate problem from the CIL.",
    traps: "Obfuscation renames metadata and sometimes encrypts the method bodies; the entry point and the module initialiser are both real entry points.",
    reference: "ECMA-335 defines the CLI, the instruction set and the metadata.",
};

const NEOGEO: MachineNote = MachineNote {
    cpu: "Motorola 68000 at 12 MHz for the game, a Zilog Z80 at 4 MHz for sound, and the LSPC2 video chip. The 68k sees cartridge ROM through a set of fixed banks selected by writing to registers at $2xxxxx and $3xxxxx; the Z80 sees its own 64 KB with the sound driver and the YM2610.",
    memory: "The 68k address space is partitioned by the cartridge's P ROMs: $000000-$0FFFFF is the fixed bank and the first switchable banks, $200000 and $300000 are the switch registers, and work RAM sits at $100000. The Z80 has 2 KB of its own RAM and a mailbox the 68k writes.",
    peripherals: "LSPC2 with a fixed tilemap of 32x32, 384 sprites with 16x16 tiles and per-sprite shrink, palette RAM at $3A0000. YM2610 FM and ADPCM through the Z80. Input is read from the 68k through the BIOS work RAM the BIOS fills.",
    traps: "The cartridge is a set of separate ROM chips with their own banking; a single flat image will not run. The BIOS performs the boot, the eye-catcher and the controller read, so a build without it starts nowhere. The LSPC2 has no per-scanline scroll, only per-column, which changes how a port must draw.",
    reference: "The NeoGeo Development Wiki documents the banking, the LSPC2 and the BIOS calls.",
};

const CPS1: MachineNote = MachineNote {
    cpu: "Motorola 68000 at 10 MHz for the game and a Zilog Z80 for sound. The 68k sees the graphics ROMs as an object stream, not as a framebuffer: the game builds a display list in work RAM that a custom chip turns into sprites and tiles.",
    memory: "68k program ROM at $000000, work RAM at $FF0000, the audio Z80 at $F00000 with a shared mailbox, the CPS-A/B registers at $800000, and input through the same block. The graphics ROMs are read-only data the display list points into.",
    peripherals: "CPS-A and CPS-B: tilemaps, an object list of up to 256 entries with per-object scroll and palette, and priority mixing. The QSound or the YM2151 with an OKI6295 for audio. Three kick harnesses are read through the same input block.",
    traps: "Rendering is a display list, so drawing the tilemap directly loses every moving object. The CPS-B chip's priority table decides what covers what and lives in a register block. The board is a multi-ROM set with a PAL for address decoding.",
    reference: "The MAME driver source (cps1.cpp) is the practical reference for the register map and the ROM layout.",
};

const CPS2: MachineNote = MachineNote {
    cpu: "Motorola 68000 at 16 MHz plus a Z80 for sound, with the game program stored encrypted in the QSound ROM and decrypted by the board's own hardware. The CPS-B registers are the same family as CPS1 but extended.",
    memory: "Program ROM at $000000, work RAM at $FF0000, the CPS-B registers at $800000-$80FFFF, the Z80 at $900000 with a shared block at $F00000. The encryption keys are per-board and live in a battery-backed module or in the ROM set's key table.",
    peripherals: "The same CPS-A/B tilemap and object system as CPS1 with more objects and a wider palette. QSound for audio, driven by the Z80.",
    traps: "The program is encrypted with a per-board key and a per-game substitution table; without decrypting it first, nothing decodes. The battery that holds the key is the reason the hardware dies, so a software key from the ROM set is the normal route.",
    reference: "The MAME cps2.cpp driver and the CPS2 decryption notes document the key schedule.",
};

const SYSTEM16: MachineNote = MachineNote {
    cpu: "Sega System 16: a Motorola 68000 at 10 MHz for the game, a Z80 for sound, and a custom tilemap and sprite chip. Later versions add a second 68k for the sprites.",
    memory: "68k program ROM, work RAM, a tilemap RAM and a sprite list, a text layer, and the I/O block for controllers and DIP switches. Sound runs on its own Z80 with a YM2151.",
    peripherals: "Tilemap and sprite generators with per-tile palettes, a text layer for the score, and the I/O chip for input. The sprite list is a table in RAM the game writes each frame.",
    traps: "The sprite list and the tilemap have separate palettes and priority rules; the text layer normally sits above everything. Input is inverted on some boards: a zero bit is a pressed button.",
    reference: "The MAME segas16b.cpp driver documents the memory map and the I/O.",
};

const ARCADE: MachineNote = MachineNote {
    cpu: "Unknown until the board is identified. Arcade hardware is a set of boards, each with its own CPUs, custom graphics chips and sound chips; the first task is to identify the board and its chip set from the ROM set's layout, the driver list or the board markings.",
    memory: "Depends on the board. The common pattern is a program ROM, work RAM, a tilemap RAM, a sprite list in RAM and an I/O block; several boards add a second CPU for sound or for sprites.",
    peripherals: "Custom graphics chips that read a display list from RAM, a sound CPU with its own ROM and mailbox, and an input block that may invert or encode the controls. DIP switches select the region, the difficulty and the coinage.",
    traps: "The display list is the frame: drawing a tilemap without honouring it loses the moving objects. The input polarity and the DIP switches change what the game does. Most boards need several ROM chips loaded at their own addresses, not one flat file.",
    reference: "The MAME driver source is the practical reference once the board is named; the ROM set's filename usually names it.",
};

pub(crate) fn machine_note(family: MachineFamily) -> &'static MachineNote {
    match family {
        MachineFamily::Nes => &NES,
        MachineFamily::Snes => &SNES,
        MachineFamily::Genesis => &GENESIS,
        MachineFamily::Gb => &GAMEBOY,
        MachineFamily::Gba => &GBA,
        MachineFamily::N64 => &N64,
        MachineFamily::NeoGeo => &NEOGEO,
        MachineFamily::Cps1 => &CPS1,
        MachineFamily::Cps2 => &CPS2,
        MachineFamily::System16 => &SYSTEM16,
        MachineFamily::Arcade => &ARCADE,
        MachineFamily::M68000 => &M68000,
        MachineFamily::X86 => &X86,
        MachineFamily::Arm => &ARM,
        MachineFamily::Dotnet => &DOTNET,
    }
}

pub(crate) fn machine_block(note: &MachineNote) -> String {
    format!(
        "The target's machine, before you plan anything about it:\n\
         - CPU: {}\n\
         - Memory map: {}\n\
         - Chips and registers: {}\n\
         - Traps that pass a quick check and break the game: {}\n\
         - Reference: {}\n\
         Treat these as the starting vocabulary, not as a substitute for the specialist's evidence: confirm the mapper, the bank layout and the register use against the bytes before you commit a plan to them.",
        note.cpu, note.memory, note.peripherals, note.traps, note.reference
    )
}

