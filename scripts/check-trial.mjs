// Runs the two trial setups the way another program would, in a temporary folder.
// Usage: node scripts/check-trial.mjs   (after scripts/make-trial.ps1)
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';

const root = path.resolve(import.meta.dirname, '..');
const from = path.join(root, 'paket', 'deneme');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'karasu-setup-'));
const exe = v => path.join(tmp, `setup-${v}.exe`);
for (const v of ['1.0.0', '1.1.0']) fs.copyFileSync(path.join(from, `karasu-sample-${v}-pretend-setup.exe`), exe(v));
const pc = path.join(tmp, 'Trial PC');
const app = path.join(pc, 'Program Files', 'Karasu', 'Karasu Sample');
const own = path.join(pc, 'Program Files', 'Karasu', 'Setup', 'karasu-sample', 'setup.exe');
const setting = path.join(pc, 'ProgramData', 'KarasuSample', 'setting.txt');
const run = (file, args, env = {}) => {
  const r = spawnSync(file, args, { encoding: 'utf8', timeout: 60000, env: { ...process.env, ...env } });
  let said;
  try { said = JSON.parse(r.stdout); } catch { said = r.stdout; }
  console.log(path.basename(file), args.join(' '), '->', r.status, JSON.stringify(said?.notes ?? said));
  return { code: r.status, said };
};
const silent = (file, ...args) => run(file, [...args, '--silent']).code;
const sleep = ms => new Promise(r => setTimeout(r, ms));
const left = () => fs.readdirSync(pc, { recursive: true, withFileTypes: true })
  .filter(e => e.isFile() && !e.parentPath.startsWith(path.join(pc, 'Windows'))).map(e => e.name);

try {
  // Nothing beside the exe is loaded, neither at the start nor while the pages are drawn.
  const plant = path.join(tmp, 'plant');
  fs.mkdirSync(plant);
  fs.writeFileSync(path.join(plant, 'plant.rs'), `
#[no_mangle]
pub extern "system" fn DllMain(m: isize, why: u32, _: usize) -> i32 {
    extern "system" { fn GetModuleFileNameW(m: isize, b: *mut u16, n: u32) -> u32; }
    if why == 1 {
        let mut b = [0u16; 600];
        let n = unsafe { GetModuleFileNameW(m, b.as_mut_ptr(), 600) } as usize;
        let _ = std::fs::write(String::from_utf16_lossy(&b[..n]) + ".loaded", "x");
    }
    1
}`);
  execFileSync('rustc', ['--crate-type', 'cdylib', '-C', 'target-feature=+crt-static', '-o', path.join(plant, 'plant.dll'), path.join(plant, 'plant.rs')], { stdio: 'pipe' });
  // The first ones are what the window really loads: by name at the start (dwmapi) or later.
  const late = ['dwmapi', 'uxtheme', 'kernel.appcore', 'dataexchange', 'twinapi.appcore', 'explorerframe', 'powrprof', 'umpdc', 'textinputframework'];
  const names = [...late, 'cryptbase', 'cryptsp', 'bcrypt', 'bcryptprimitives', 'rsaenh', 'uxtheme', 'dwmapi', 'propsys', 'version',
    'winmm', 'profapi', 'textshaping', 'userenv', 'dxgi', 'd3d11', 'dcomp', 'oleacc', 'wintypes', 'coremessaging', 'coreuicomponents',
    'textinputframework', 'windows.storage', 'linkinfo', 'ntshrui', 'cscapi', 'apphelp', 'wldp', 'iertutil', 'secur32', 'sspicli',
    'comctl32', 'shcore', 'dbghelp', 'opengl32', 'uiautomationcore', 'winspool.drv', 'windowscodecs', 'twinapi.appcore', 'ntmarta', 'dwrite', 'srvcli', 'netutils'];
  const target = path.join(plant, 'setup.exe');
  fs.copyFileSync(exe('1.0.0'), target);
  for (const n of names) fs.copyFileSync(path.join(plant, 'plant.dll'), path.join(plant, n.includes('.drv') ? n : `${n}.dll`));
  // The sample app has no such protection. It shows that the planted files work: one it names
  // itself keeps it from starting, one that is loaded later leaves its mark.
  const taken = (await Promise.all(late.map(async n => {
    const bare = path.join(tmp, 'bare', n);
    fs.mkdirSync(bare, { recursive: true });
    fs.copyFileSync(path.join(root, 'target', 'release', 'karasu-sample.exe'), path.join(bare, 'sample.exe'));
    fs.copyFileSync(path.join(plant, 'plant.dll'), path.join(bare, `${n}.dll`));
    const p = spawn(path.join(bare, 'sample.exe'), [], { stdio: 'ignore' });
    const gone = new Promise(r => p.on('exit', r));
    for (let i = 0; i < 40 && p.exitCode === null; i++) await sleep(100);
    const mark = fs.existsSync(path.join(bare, `${n}.dll.loaded`)) ? 'loaded' : p.exitCode === null ? '' : 'not started';
    p.kill();
    await gone;
    return mark && `${n} (${mark})`;
  }))).filter(Boolean);
  console.log('taken without protection:', taken.join(', '));
  assert.ok(taken.length > 0, 'the planted files do not work');
  // And one that is asked for by name later: it leaves its mark, unless `main` began as ours does.
  const ask = path.join(tmp, 'ask');
  fs.mkdirSync(ask);
  fs.copyFileSync(path.join(plant, 'plant.dll'), path.join(ask, 'cryptbase.dll'));
  fs.writeFileSync(path.join(ask, 'ask.rs'), `
#[link(name = "kernel32")] extern "system" { fn SetDefaultDllDirectories(f: u32) -> i32; fn LoadLibraryA(n: *const u8) -> isize; }
fn main() { unsafe {
    if std::env::args().len() > 1 { SetDefaultDllDirectories(0x800); }
    LoadLibraryA(b"cryptbase.dll\\0".as_ptr());
} }`);
  execFileSync('rustc', ['-o', path.join(ask, 'ask.exe'), path.join(ask, 'ask.rs')], { stdio: 'pipe' });
  const mark = path.join(ask, 'cryptbase.dll.loaded');
  spawnSync(path.join(ask, 'ask.exe'), ['safe']);
  assert.ok(!fs.existsSync(mark));
  spawnSync(path.join(ask, 'ask.exe'));
  assert.ok(fs.existsSync(mark));
  assert.equal(run(target, ['--install', '--silent']).code, 0);
  assert.equal(run(target, ['--shots', path.join(plant, 'shots')]).code, 0);
  assert.deepEqual(fs.readdirSync(plant).filter(f => f.endsWith('.loaded')), []);

  // The user's variables neither crash nor steer it.
  assert.equal(run(target, ['--shots', path.join(plant, 'shots2')], {
    SLINT_SCALE_FACTOR: 'x', SLINT_BACKEND: 'nothing', SystemDrive: plant, ProgramData: plant, windir: plant, ALLUSERSPROFILE: plant,
  }).code, 0);
  assert.ok(fs.readFileSync(path.join(plant, 'shots', 'install-dark.bmp')).equals(fs.readFileSync(path.join(plant, 'shots2', 'install-dark.bmp'))));

  assert.equal(silent(exe('1.0.0'), '--uninstall'), 18);
  assert.equal(silent(exe('1.0.0'), '--repair'), 18);
  assert.equal(silent(exe('1.0.0')), 2);
  assert.equal(silent(exe('1.0.0'), '--install'), 0);
  // Silent never opens the app, which would write this file at once.
  await sleep(1500);
  assert.ok(!fs.existsSync(path.join(path.dirname(setting), 'cache.txt')));
  fs.mkdirSync(path.dirname(setting), { recursive: true });
  fs.writeFileSync(setting, 'mine');

  // The real app holds its lock.
  const p = spawn(path.join(app, 'karasu-sample.exe'), { stdio: 'ignore' });
  try {
    await sleep(1500);
    assert.equal(p.exitCode, null);
    assert.equal(silent(exe('1.1.0'), '--install'), 11);
    assert.equal(silent(own, '--uninstall'), 11);
  } finally {
    const gone = new Promise(r => p.on('exit', r));
    p.kill();
    await gone;
  }
  assert.equal(silent(exe('1.1.0'), '--install'), 0);
  assert.equal(silent(exe('1.0.0'), '--install'), 12);
  assert.equal(fs.readFileSync(path.join(app, 'docs', 'about.txt'), 'utf8'), 'Karasu Sample 1.1.0\n');

  // The installed setup repairs, and removes itself.
  fs.writeFileSync(path.join(app, 'docs', 'about.txt'), 'broken');
  assert.equal(silent(own, '--repair'), 0);
  assert.equal(fs.readFileSync(path.join(app, 'docs', 'about.txt'), 'utf8'), 'Karasu Sample 1.1.0\n');
  assert.equal(silent(own, '--uninstall'), 0);
  const rest = left();
  assert.equal(rest.length, 2, rest.join());
  assert.ok(rest.includes('setting.txt') && rest.some(f => /^removed-[0-9a-f]{32}\.exe$/.test(f)), rest.join());

  // Again before the restart, and this time from the download and with the settings.
  assert.equal(silent(exe('1.1.0'), '--install'), 0);
  assert.equal(silent(exe('1.1.0'), '--uninstall', '--delete-settings'), 0);
  assert.ok(left().every(f => f.startsWith('removed-')), left().join());

  // A single wrong bit, as after a bad download: in the head of the package, in the setup that stays,
  // in the checksum. Nothing is installed.
  const good = fs.readFileSync(exe('1.0.0'));
  const at = good.lastIndexOf('KARASU1\n');
  assert.ok(at > 0);
  const sums = [...good.toString('latin1').matchAll(/[0-9a-f]{64}\n[0-9a-f]{64}\n/g)].at(-1).index;
  const name = good.indexOf('Karasu Sample', at);
  const setupIn = (() => { // the largest gap between the parts is the packed setup
    const end = at + 12 + good.readUInt32LE(at + 8);
    return sums > end ? sums - 5000 : end - 5000;
  })();
  const before = left().length;
  for (const [what, where] of [['name', name], ['magic', at], ['setup', setupIn], ['sums', sums + 70]]) {
    const bad = Buffer.from(good);
    bad[where] ^= 1;
    fs.writeFileSync(path.join(tmp, 'bad.exe'), bad);
    assert.equal(silent(path.join(tmp, 'bad.exe'), '--install'), 15, what);
    assert.equal(left().length, before, what);
  }

  // A copy without its package is of no use anywhere else.
  const lone = path.join(tmp, 'lone.exe');
  assert.equal(silent(exe('1.0.0'), '--install'), 0);
  fs.copyFileSync(own, lone);
  fs.copyFileSync(path.join(path.dirname(own), 'package.bin'), path.join(tmp, 'package.bin'));
  assert.equal(silent(lone, '--install'), 15);
  console.log('all good');
} finally {
  for (let i = 0; ; i++) {
    try { fs.rmSync(tmp, { recursive: true, force: true }); break; } catch (e) { if (i > 10) throw e; await sleep(300); }
  }
}
