// Standalone browser container writer. Only whole-MiB raw disks up to 2 GiB.
// Sparse sources describe the initial non-zero prefix plus a logical length.
const BerryDisk = (() => {
  'use strict';
  const MiB = 1048576, sector = 512;
  const ceil = (n, multiple) => Math.ceil(n / multiple) * multiple;
  function buffer(n) {
    const bytes = new Uint8Array(n), view = new DataView(bytes.buffer);
    return {bytes,
      u16: (i,v) => view.setUint16(i,v,true),
      u32: (i,v) => view.setUint32(i,v,true),
      str: (i,s) => bytes.set(new TextEncoder().encode(s),i)};
  }
  function profile(edition, mib) {
    if (!['core','desktop'].includes(edition) || !Number.isInteger(mib) || mib<16 || mib>2047)
      throw Error('请选择 16 至 2047 之间的整数 MiB。');
    const sectors = mib * 2048;
    let spc = 4;
    while (sectors > spc * 65536) spc *= 2;
    const fat = Math.ceil(sectors / (spc * 256));
    const root = MiB + (1 + 2 * fat) * sector;
    const {bytes,u16,u32,str} = buffer(root + 32);
    str(0,edition==='desktop'?'BerryOS Desk v1!':'BerryOS Core v1!');
    bytes[450]=6; u32(454,2048); u32(458,sectors); u16(510,0xaa55);
    const bp=MiB;
    bytes.set([0xeb,0x3c,0x90],bp); str(bp+3,'BERRYOS ');
    u16(bp+11,512); bytes[bp+13]=spc; u16(bp+14,1); bytes[bp+16]=2;
    u16(bp+17,512);
    if(sectors<65536) u16(bp+19,sectors); else u32(bp+32,sectors);
    bytes[bp+21]=0xf8; u16(bp+22,fat); u16(bp+24,63); u16(bp+26,255);
    u32(bp+28,2048); bytes[bp+38]=0x29; u32(bp+39,0x42525953);
    str(bp+43,'BERRYDATA  FAT16   '); u16(bp+510,0xaa55);
    for(const i of [1,1+fat]) u32(bp+i*sector,0xfffffff8);
    str(root,'BERRYDATA  '); bytes[root+11]=8; u16(root+24,0x5021);
    return {bytes, size:(mib+1)*MiB};
  }
  // Skip unallocated blocks. Do not allocate or scan the implicit zero tail.
  function chunks(bytes, unit, map) {
    const parts=[];
    const words=new Uint32Array(bytes.buffer,bytes.byteOffset,bytes.byteLength/4);
    for(let pos=0;pos<bytes.length;pos+=unit){
      const end=Math.min(bytes.length,pos+unit);
      let p=pos/4;
      while(p<end/4 && words[p]===0) p++;
      if(p===end/4) continue;
      map(pos/unit,parts.length);
      if(end-pos===unit) parts.push(bytes.subarray(pos,end));
      else {
        const padded=new Uint8Array(unit);
        padded.set(bytes.subarray(pos,end)); parts.push(padded);
      }
    }
    return parts;
  }
  function vdi({bytes,size}) {
    const blocks=size/MiB, start=ceil(512+blocks*4,512);
    const {bytes:header,u32,str}=buffer(start);
    str(0,'<<< BerryOS Virtual Disk Image >>>\n');
    u32(64,0xbeda107f); u32(68,0x10001); u32(72,384); u32(76,1);
    u32(340,512); u32(344,start); u32(360,512); u32(368,size);
    u32(376,MiB); u32(384,blocks);
    for(const offset of [392,408]){
      const id=crypto.getRandomValues(new Uint8Array(16));
      id[7]=(id[7]&15)|64; id[8]=(id[8]&63)|128; header.set(id,offset);
    }
    header.fill(255,512,512+4*blocks);
    const parts=chunks(bytes,MiB,(index,physical)=>u32(512+index*4,physical));
    u32(388,parts.length);
    return new Blob([header,...parts],{type:'application/octet-stream'});
  }
  function vmdk({bytes,size},name) {
    if(!/^[a-zA-Z0-9_.-]+\.vmdk$/.test(name)) throw Error('无效的磁盘文件名。');
    // Monolithic sparse v1, 128-sector grains and mirrored grain directories.
    const sectors=size/sector, grains=128, tables=Math.ceil(sectors/(grains*512));
    const dirSectors=Math.ceil(tables/128), backup=21;
    const main=backup+dirSectors+tables*4;
    const overhead=ceil(main+dirSectors+tables*4,grains);
    const {bytes:header,u32,str}=buffer(overhead*512);
    u32(0,0x564d444b); u32(4,1); u32(8,3);
    // All 64-bit fields fit in the low 32 bits, high words start zeroed.
    u32(12,sectors); u32(20,grains); u32(28,1); u32(36,20); u32(44,512);
    u32(48,backup); u32(56,main); u32(64,overhead); header.set([10,32,13,10],73);
    const cid=(crypto.getRandomValues(new Uint32Array(1))[0] % 0xffffffff).toString(16).padStart(8,'0');
    str(512,`# Disk DescriptorFile\nversion=1\nCID=${cid}\nparentCID=ffffffff\ncreateType="monolithicSparse"\n\n# Extent description\nRW ${sectors} SPARSE "${name}"\n\n# The Disk Data Base\n#DDB\n\nddb.virtualHWVersion = "4"\nddb.geometry.cylinders = "${Math.floor(sectors/1008)}"\nddb.geometry.heads = "16"\nddb.geometry.sectors = "63"\nddb.adapterType = "ide"\n`);
    for(const dir of [backup,main]){
      for(let i=0;i<tables;i++) u32(dir*512+i*4,dir+dirSectors+i*4);
    }
    const parts=chunks(bytes,grains*sector,(index,physical)=>{
      for(const dir of [backup,main]) u32((dir+dirSectors)*512+index*4,overhead+physical*grains);
    });
    return new Blob([header,...parts],{type:'application/octet-stream'});
  }
  function encode(source,fmt,name){
    const {bytes,size}=source;
    if(!(bytes instanceof Uint8Array) || !Number.isInteger(size/MiB) || size<MiB || size>2048*MiB ||
       bytes.byteLength>size || bytes.byteLength%4 || bytes.byteOffset%4) throw Error('磁盘容量或扇区对齐不正确。');
    if(fmt==='vdi') return vdi(source);
    if(fmt==='vmdk') return vmdk(source,name);
    throw Error('不支持此磁盘格式。');
  }
  return {profile,encode};
})();
