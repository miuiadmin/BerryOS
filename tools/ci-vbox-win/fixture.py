"""Reproducible VDI identity and Windows installer for a fixed x86 preview source."""
import hashlib
from pathlib import Path
import struct
import uuid

SOURCE = 'b926e2d9870125111ef721d32737016325828965'
TAGS = {'interpreter': 'IEM', 'hwvirt': 'HM', 'native-api': 'NEM'}
STAGES = ('boot', 'edit', 'scroll', 'history', 'restore', 'resume', 'cancel', 'after-cancel')


def stabilize_envelope(mode, raw_hash, new_vdi):
    # qemu-img generates two random UUIDs. Scope them to this exact raw disk,
    # not a user's old installation. The builder compares two independent
    # runs before uploading the VDI and binding the plan to the Windows jobs.
    data = bytearray(new_vdi.read_bytes())
    if struct.unpack_from('<4I', data, 64) != (0xbeda107f, 0x10001, 0x180, 1):
        raise ValueError('Expected a dynamic VDI 1.1 image')
    prefix = f'https://github.com/miuiadmin/BerryOS/commit/{SOURCE}/{mode}/{raw_hash}'
    data[392:424] = b''.join(uuid.uuid5(uuid.NAMESPACE_URL, prefix + suffix).bytes_le
                            for suffix in ('/create', '/modify'))
    new_vdi.write_bytes(data)


def vm_name(mode, engine):
    return f'BerryOS-{SOURCE[:9]}-{TAGS[engine]}-{mode}'


def installer(mode, disk_hash, engine='interpreter'):
    if mode not in ('Large', 'Standard') or len(disk_hash) != 64 or any(
            ch not in '0123456789abcdef' for ch in disk_hash):
        raise ValueError('Invalid installer parameters')
    if engine not in TAGS:
        raise ValueError('Unsupported installer engine')
    source = Path(__file__).with_name('install.cmd.in').read_text(encoding='ascii')
    data = source.replace('@BUILD@', SOURCE[:9]).replace('@MODE@', mode).replace('@SHA@', disk_hash)
    data = data.replace('@TAG@', TAGS[engine]).replace('@ENGINE@', engine)
    data = data.replace('@KIT@', 'kit' if engine == 'interpreter' else r'..\kit')
    return data.replace('\n', '\r\n').encode('ascii')


def installer_hash(mode, disk_hash, engine='interpreter'):
    return hashlib.sha256(installer(mode, disk_hash, engine)).hexdigest()
