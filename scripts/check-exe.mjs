// Looks into a finished setup without starting it: node scripts/check-exe.mjs setup.exe [--trial]
import fs from 'node:fs';
import assert from 'node:assert/strict';

const b = fs.readFileSync(process.argv[2]);
const trial = process.argv.includes('--trial');
const pe = b.readUInt32LE(0x3c), opt = pe + 24;
assert.equal(b.readUInt16LE(opt), 0x20b, '64 bit');
const count = b.readUInt16LE(pe + 6), table = opt + b.readUInt16LE(pe + 20);
const sections = Array.from({ length: count }, (_, i) => table + i * 40)
  .map(s => ({ at: b.readUInt32LE(s + 12), size: b.readUInt32LE(s + 16), raw: b.readUInt32LE(s + 20) }));
const file = rva => { const s = sections.find(s => rva >= s.at && rva < s.at + s.size); return rva - s.at + s.raw; };
const text = rva => { const a = file(rva); return b.toString('latin1', a, b.indexOf(0, a)); };
const dir = i => b.readUInt32LE(opt + 112 + i * 8);
const names = (start, step, field) => {
  const out = [];
  for (let a = file(start); b.readUInt32LE(a + field); a += step) out.push(text(b.readUInt32LE(a + field)).toLowerCase());
  return out;
};
const now = names(dir(1), 20, 12), later = dir(13) ? names(dir(13), 32, 4) : [];
const flags = b.readUInt16LE(file(dir(10)) + 78);
const level = /requestedExecutionLevel level="(\w+)"/.exec(b.toString('latin1'))?.[1];
console.log({ level, flags: '0x' + flags.toString(16), delayed: later, named: now.join(' ') });
assert.equal(level, trial ? 'asInvoker' : 'requireAdministrator');
assert.equal(flags, 0x800);
assert.ok(!['advapi32.dll', 'cryptbase.dll', 'userenv.dll'].some(n => now.includes(n)));
assert.equal(b.includes('Trial PC'), trial);
console.log('good');
