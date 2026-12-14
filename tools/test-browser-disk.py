#!/usr/bin/env python3
"""Check browser-written sparse media with independent raw and QEMU oracles."""
import json
from pathlib import Path
import subprocess
import tempfile

from core_data import create


HERE = Path(__file__).resolve().parent
NODE = '''
const fs=require('node:fs');
const assert=require('node:assert/strict');
const crypto=require('node:crypto').webcrypto;
const {Blob}=require('node:buffer');
'''
CHECK = '''
(async()=>{
 for(const bad of [-1,0,15,2048,16.5,NaN,Infinity])
   assert.throws(()=>BerryDisk.profile('desktop',bad));
 assert.throws(()=>BerryDisk.profile('core-preview',16));
 const content=new Uint8Array(fs.readFileSync('fixture.img'));
 for(const fmt of ['vdi','vmdk']){
   async function write(n,source){
     const name=n+'.'+fmt;
     const b=BerryDisk.encode(source,fmt,name);
     fs.writeFileSync(name,Buffer.from(await b.arrayBuffer()));
   }
   await write('fixture',{bytes:content,size:content.length});
   for(const [ed,mib] of samples) await write(`${ed}-${mib}MiB`,BerryDisk.profile(ed,mib));
 }
})().catch(e=>{console.error(e);process.exitCode=1});
'''


def main():
    samples = [('core',16),('desktop',31),('core',32),('desktop',73),('core',128),
               ('desktop',129),('core',256),('desktop',513),('core',1025),('desktop',2047)]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        # Distinct values around grain/block edges and an entire hole in the middle.
        raw = bytearray(4 * 1048576)
        for i, n in enumerate((0, 65535, 65536, 1048575, 2097152, len(raw)-1)):
            raw[n] = 17 + i
        (root / 'fixture.img').write_bytes(raw)
        for edition, mib in samples:
            create(root / f'{edition}-{mib}MiB.img', desktop=edition=='desktop', mib=mib)
        script = NODE + (HERE / 'browser-disk.js').read_text(encoding='utf-8')
        script += '\nconst samples=' + json.dumps(samples) + ';\n' + CHECK
        subprocess.run(['node', '-'], cwd=root, input=script, text=True, check=True)
        for source in root.glob('*.img'):
            for fmt in ('vdi', 'vmdk'):
                disk = source.with_suffix('.' + fmt)
                info = json.loads(subprocess.check_output(['qemu-img', 'info', '--output=json', disk]))
                if (info['format'] != fmt or info['virtual-size'] != source.stat().st_size
                        or 'backing-filename' in info):
                    raise ValueError(f'wrong disk layout: {disk.name}')
                if source.stem != 'fixture' and disk.stat().st_size > 3 * 1048576:
                    raise ValueError('empty profile was not sparse')
                subprocess.run(['qemu-img', 'check', '-q', '-f', fmt, disk], check=True)
                subprocess.run(['qemu-img', 'compare', '-q', '-f', 'raw', '-F', fmt, source, disk], check=True)
    print('Browser export: 22 independent QEMU comparisons passed')


if __name__ == '__main__':
    main()
