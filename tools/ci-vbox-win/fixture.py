"""Replay the VDI envelopes from Actions 50499712520 and verify the current installer pair."""
import hashlib
from pathlib import Path
import struct

# qemu-img assigns two random UUIDs to a newly created VDI. The raw data must
# already be byte-identical before restoring those fields on a new CI file.
PLAN = '906c4836e9c55ec02d3325e7516211364c24595886691d2edaaabe5f4c8c49d9'
PINS = {
    'Large': {
        'raw': 'df33da048722cac636b81cbb38de27e467dcda20fafe21ce2e7cc5188c2b76c5',
        'ids': '1485996aec6afd4994bd94ec0f42d5884d4ada8f4c49a040a7639400a9039d19',
        'vdi': '95fd81f121f10dac9d47e2d5284b2af83e9a1ca26d4ab3d7c0563d7ac1344e67',
        'cmd': 'b7aaa3646d3dfa559ca07a869e53ccbb3a2c67426f72f2c12bcfdc9b4e1aaa2c',
    },
    'Standard': {
        'raw': '12f11b2f03caf19657a76a9addc649b2dc773d019f6c14a460bfb4b9d4ad8d5e',
        'ids': '26654f91366ad94488ce4c655d88d7672f9ff9062b6ed14dadba3946a58983c3',
        'vdi': '4c3de8242c408bacfbc6add8da022a8afee712ca2638f68bd2222ea8228790c5',
        'cmd': '57df632236bc619bbf33ee2ce0e93e05c4d84f6990adf7018ff98745a9d240b2',
    },
}


def restore_envelope(mode, raw_hash, new_vdi):
    pin = PINS[mode]
    if raw_hash != pin['raw']:
        raise ValueError(f'{mode}: source image differs from run 50499712520')
    data = bytearray(new_vdi.read_bytes())
    if struct.unpack_from('<4I', data, 64) != (0xbeda107f, 0x10001, 0x180, 1):
        raise ValueError('Expected a dynamic VDI 1.1 image')
    data[392:424] = bytes.fromhex(pin['ids'])
    if hashlib.sha256(data).hexdigest() != pin['vdi']:
        raise ValueError(f'{mode}: VDI layout drift')
    new_vdi.write_bytes(data)


def installer(mode):
    pin = PINS[mode]
    source = Path(__file__).with_name('install.cmd.in').read_text(encoding='ascii')
    data = source.replace('@MODE@', mode).replace('@SHA@', pin['vdi']).replace('\n', '\r\n').encode('ascii')
    if hashlib.sha256(data).hexdigest() != pin['cmd']:
        raise ValueError(f'{mode}: installer drift')
    return data
