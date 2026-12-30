#!/usr/bin/env python3
"""Check renderer call sites in the original PC 1.0.789.0 executable.

    EARS_GF2_DIR=GAME python3 research/render_commands.py

Requires capstone. Prints sites in instruction order, including alternative
branches, not an observed frame. See docs/analysis/renderer.md section 12.
"""
import math
from pathlib import Path
import struct
import tomllib

from capstone import Cs, CS_ARCH_X86, CS_MODE_32
from capstone.x86_const import X86_OP_IMM, X86_OP_MEM, X86_REG_EDI

from exe_xrefs import Exe

DATA = Path(__file__).resolve().parents[1] / 'data' / 'gf2'


def require(ok, label):
    if not ok:
        raise ValueError(f'Unexpected code or game data at {label}')


def frame(exe, cs):
    sends = {}
    for line in (DATA / 'bus_sites.tsv').read_text(encoding='utf-8').splitlines():
        if line.startswith('send\t'):
            fields = line.split('\t')
            sends[int(fields[1], 16)] = fields[4:7]
    notes = tomllib.loads((DATA / 'messages.toml').read_text(encoding='utf-8'))['message']
    writes = []
    names, commands = [], []
    start = 0x40e1f0
    code = exe.d[exe.off(start):exe.off(0x40e59d)]
    for ins in cs.disasm(code, start):
        addr = ins.address
        # EDI is callee-saved. It starts at zero and the only temporary
        # use on the path through 0040E365 is reset before the next send.
        if addr <= 0x40e532 and X86_REG_EDI in ins.regs_access()[1]:
            writes.append((addr, ins.mnemonic, ins.op_str))
        if ins.mnemonic == 'call' and ins.operands[0].type == X86_OP_IMM and ins.operands[0].imm == 0x408a00:
            name, data, force = sends[addr]
            names.append(name)
            # The register used for message+4 is also pushed as force.
            require((data, force) == ('none', '0'), name)
            off_force = exe.off(addr - (21 if addr == 0x40e230 else 15))
            require(exe.d[off_force:off_force+2] == bytes.fromhex('5751'), name)
            off = exe.off(addr)
            require(exe.d[off-9:off] == bytes.fromhex('897c2420 c644242400'), hex(addr))
            require(f'0x{addr:08X}' in notes[name]['source'], name)
            print(f'{addr:08X} send {name}')
        elif (ins.mnemonic == 'mov' and ins.operands[0].type == X86_OP_MEM
              and ins.operands[1].type == X86_OP_IMM):
            table = ins.operands[1].imm
            if 0x110afa0 <= table <= 0x110b090 or table == 0x110b640:
                read, run = struct.unpack_from('<II', exe.d, exe.off(table))
                require(0x400000 <= read < 0xd5435a and 0x400000 <= run < 0xd5435a, hex(table))
                commands.append((addr, run))
                print(f'{addr:08X} command {table:08X} read {read:08X} run {run:08X}')
    require(writes == [(0x40e201, 'xor', 'edi, edi'),
                       (0x40e365, 'lea', 'edi, [esi + 0x70]'),
                       (0x40e3cb, 'xor', 'edi, edi')], 'EDI in frame dispatcher')
    require(names == ['iMsgBeforeRender', 'iMsgPreRender', 'iMsgDoRender',
                      'iMsgDoRenderFullScreen', 'iMsgPreShowRaster'], 'frame messages')
    require([a for a, run in commands if run == 0x40de70] == [0x40e46c, 0x40e4ff],
            'view commands')


def sites(exe, cs):
    def instruction(addr):
        pos = exe.off(addr)
        return next(cs.disasm(exe.d[pos:pos + 15], addr, 1))

    for addr, flag in ((0x40e477, 0), (0x40e50a, 1)):
        ins = instruction(addr)
        require(ins.mnemonic == 'mov' and ins.operands[0].type == X86_OP_MEM
                and ins.operands[0].size == 1 and ins.operands[1].type == X86_OP_IMM
                and ins.operands[1].imm == flag, hex(addr))
    # First pass 26 on the scene branch, then a loop while ESI <= 25.
    # Check query table bounds and the separate retry limits as well.
    for addr, op, value in (
        (0x40d7fb, 'push', 26), (0x40d82d, 'cmp', 25), (0x40d830, 'jbe', 0x40d820),
        (0x427313, 'mov', 0x12083e8), (0x42734a, 'cmp', 0x12083e8 + 512 * 16),
        (0x427edb, 'cmp', 128), (0x427bd8, 'cmp', 2), (0x427b52, 'cmp', 300),
        (0x42c518, 'cmp', 4), (0x42cdcf, 'cmp', 3), (0x506d0b, 'mov', 512),
        (0x40d7ee, 'mov', 26), (0x40d80c, 'mov', 25), (0x434947, 'jae', 0x4349a6),
        (0x43496c, 'cmp', 1), (0x434983, 'cmp', 2),
        (0x43481c, 'jb', 0x434810), (0x4348cc, 'ja', 0x4348c0),
        (0x41fea6, 'mov', 13), (0x41feb3, 'mov', 13), (0x41fec7, 'jbe', 0x41feb8),
        (0x42dc5e, 'cmp', 49), (0x41f308, 'jne', 0x41f394),
        (0x42e88c, 'push', 4), (0x42e890, 'push', 0x42dda0),
        (0x4314b8, 'cmp', 49), (0x43163a, 'cmp', 1280), (0x431640, 'jb', 0x431646),
        (0x42acc8, 'mov', 7), (0x42acd2, 'mov', 0), (0x42acdc, 'mov', 32),
        (0x41e5a1, 'mov', 6), (0x42ac3a, 'mov', 0), (0x42ac7d, 'mov', 1),
        (0x434bac, 'cmp', 28), (0x4e9a52, 'add', 7 * 48), (0x4e9a58, 'mov', 0x4e9980),
        (0x6d03fe, 'push', 0xd487bf84),
    ):
        ins = instruction(addr)
        require(ins.mnemonic == op and ins.operands[-1].type == X86_OP_IMM
                and ins.operands[-1].imm == value, hex(addr))
    # Pass record: the pre/post arguments are each eight bytes past
    # their function pointers. The central loop walks command pointers.
    for addr, op, displacement in (
        (0x4349d3, 'mov', 0x12053e4), (0x4349d8, 'mov', 0x110abe8),
        (0x4349de, 'lea', 12), (0x4349e6, 'mov', -8),
        (0x434a02, 'mov', 24), (0x434a09, 'mov', 20),
        (0x434a16, 'mov', 12), (0x434a1a, 'mov', 0x12053e8),
        (0x434a3a, 'lea', 40), (0x434a3d, 'mov', 0x12053e8),
        (0x434a46, 'mov', -8), (0x434a67, 'mov', 0x110abe8),
        (0x434a6e, 'mov', 0x12053e4),
    ):
        ins = instruction(addr)
        require(ins.mnemonic == op and [arg.mem.disp for arg in ins.operands
                                        if arg.type == X86_OP_MEM] == [displacement], hex(addr))
    for addr in (0x4349f1, 0x434a20, 0x434a51):
        ins = instruction(addr)
        require(ins.mnemonic == 'call' and instruction(addr + ins.size + (0 if addr == 0x434a20 else 3)).mnemonic == 'and',
                hex(addr))
    print('Pass callbacks 004349F1 / 00434A20 / 00434A51; list 012053E4 pass 0110ABE8 command 012053E8')
    # 7 in the game's own table becomes D3DCMP_NOTEQUAL (6).
    table = instruction(0x41e569)
    require(table.mnemonic == 'jmp' and table.operands[0].mem.disp == 0x41e634
            and struct.unpack_from('<I', exe.d, exe.off(0x41e634 + 7 * 4))[0] == 0x41e5a1,
            'stencil comparison')
    for addr, index in ((0x42ac3a, 59), (0x42ac7d, 52)):
        require(instruction(addr).operands[0].mem.disp == 0x11f39d8 + index * 4, hex(addr))
    for addr, value in ((0x5063dd, 0.5), (0x506402, 2.0), (0x506425, 1.0)):
        at = instruction(addr).operands[1].mem.disp
        require(struct.unpack_from('<f', exe.d, exe.off(at))[0] == value, hex(addr))
    print('View queries: 49, 1280; stencil NOTEQUAL ref=0 mask=32; Corona -> 00505EF0')
    # Attribute zero is jump table entry zero, not the first case in address order.
    jump = instruction(0x6d0438)
    require(jump.mnemonic == 'jmp' and jump.operands[0].mem.disp == 0x6d087c
            and struct.unpack_from('<I', exe.d, exe.off(0x6d087c))[0] == 0x6d05c5,
            'FollowCameraInfo.0')
    store = instruction(0x6d05d2)
    require(store.mnemonic == 'movss' and store.operands[0].type == X86_OP_MEM
            and store.operands[0].mem.disp == 0xe51104, 'camera configuration')

    # Offsets in the 32-bit device and query tables. These are addresses
    # of method loads, not the following indirect calls.
    for method, offset, loads in (
        ('CreateQuery', 0x1d8, (0x427333, 0x42c4d3, 0x42c4f2, 0x506d27, 0x618f47)),
        ('Issue', 0x18, (0x427d70, 0x427dec, 0x42c6cb, 0x42c6e3,
                         0x42c859, 0x42c94a, 0x5062a7, 0x5063d3)),
        ('GetData', 0x1c, (0x427b99, 0x42cd83, 0x5061ad, 0x5061d7)),
        ('SetStreamSourceFreq', 0x198, (0x60c852, 0x60c985, 0x60ced1)),
    ):
        for addr in loads:
            ins = instruction(addr)
            require(ins.mnemonic == 'mov' and ins.operands[1].type == X86_OP_MEM
                    and ins.operands[1].mem.disp == offset, hex(addr))
            if method == 'CreateQuery':
                arg = instruction(addr + ins.size if addr == 0x42c4f2 else addr - 3)
                require(arg.mnemonic == 'push' and arg.operands[0].type == X86_OP_IMM
                        and arg.operands[0].imm == 9, f'query type {addr:X}')
        print(method, ' '.join(f'{a:08X}' for a in loads))
    for addr, target in ((0x40de99, 0x42e7e0), (0x40dea1, 0x40d7e0), (0x40dfa2, 0x60d8b0),
                         (0x40d7fe, 0x4349b0), (0x40d822, 0x4349b0), (0x40d833, 0x434b90),
                         (0x427be1, 0x427b00), (0x6d05c8, 0x43b210),
                         (0x427ddf, 0x60cb70), (0x42c6d2, 0x4c76e0), (0x42c872, 0x42fc70),
                         (0x42c87f, 0x42fa10), (0x42c939, 0x430180), (0x5063c5, 0x60cde0),
                         (0x512f6b, 0x60c8d0), (0x537222, 0x60c8d0), (0x537652, 0x60c8d0),
                         (0x40d7f6, 0x434940), (0x40d813, 0x434940),
                         (0x434978, 0x4347e0), (0x434993, 0x434890),
                         (0x41feab, 0x434940), (0x41feba, 0x4349b0),
                         (0x42dc54, 0x42cd20), (0x42dc6a, 0x41f2a0),
                         (0x41f345, 0x41f620), (0x41f352, 0x41f9b0), (0x41fa77, 0x41fc90),
                         (0x42e897, 0x434750), (0x4347c3, 0x434f50), (0x434ba4, 0x434af0),
                         (0x42dda6, 0x431f50), (0x4322e9, 0x431480),
                         (0x4314a8, 0x42cd20), (0x431630, 0x42cd20), (0x431683, 0x431320),
                         (0x4316ad, 0x431320), (0x4316e0, 0x431320), (0x43177f, 0x42b5d0),
                         (0x4316b8, 0x42ac10), (0x42bf1a, 0x42ac10), (0x42ac5d, 0x41e560),
                         (0x504a61, 0x507570), (0x507a3d, 0x505ef0), (0x505ef6, 0x505c90),
                         (0x4e999e, 0x506680), (0x50669b, 0x505f70), (0x505f79, 0x505c90),
                         (0x425fe4, 0x422fb0)):
        ins = instruction(addr)
        require(ins.mnemonic == 'call' and ins.operands[0].type == X86_OP_IMM
                and ins.operands[0].imm == target, hex(addr))


def camera(exe, cs):
    def scalar(addr):
        return struct.unpack_from('<f', exe.d, exe.off(addr))[0]
    initial = scalar(0xe51104)
    radians = scalar(0xe445c8)
    require(initial == 60 and math.isclose(radians, math.pi / 180, rel_tol=1e-6), 'camera constants')
    for addr in (0x6d20f5, 0x6d270f):
        pos = exe.off(addr)
        load, mul, store = cs.disasm(exe.d[pos:pos + 24], addr, 3)
        require((load.mnemonic, mul.mnemonic, store.mnemonic) == ('movss', 'mulss', 'movss')
                and load.operands[1].mem.disp == 0xe51104 and mul.operands[1].mem.disp == 0xe445c8
                and store.operands[0].mem.disp == 0x50, hex(addr))
    doc = tomllib.loads((DATA / 'tunables.toml').read_text(encoding='utf-8'))
    setting, = (t for t in doc['tunable'] if t['id'] == 'world.follow_camera.fov')
    require((setting['class'], setting['attribute']) == ('FollowCameraInfo', 0), 'follow camera')
    # 67.5 is the stock value. The comparison run sets 85 (game-bench.md §113.1).
    for angle in (initial, 67.5, 85):
        row = []
        for fov in (60, 75, 90):
            scale = math.tan(fov * radians / 2) / math.tan(60 * radians / 2)
            v = math.degrees(2 * math.atan(math.tan(angle * radians / 2) * 9 / 16 * scale))
            row.append(f'{v:.2f}')
        print(f'{angle:g} horizontal at 16:9 -> vertical, stock / fov=75 / fov=90:', ' '.join(row))


if __name__ == '__main__':
    exe = Exe()
    cs = Cs(CS_ARCH_X86, CS_MODE_32)
    cs.detail = True
    frame(exe, cs)
    sites(exe, cs)
    camera(exe, cs)
