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
for (const v of ['1.0.0', '1.1.0']) fs.copyFileSync(path.join(from, `karasu-sample-${v}-trial-setup.exe`), exe(v));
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
  const names = ['cryptbase', 'cryptsp', 'bcrypt', 'bcryptprimitives', 'rsaenh', 'uxtheme', 'dwmapi', 'propsys', 'version',
    'winmm', 'profapi', 'textshaping', 'userenv', 'dxgi', 'd3d11', 'dcomp', 'oleacc', 'wintypes', 'coremessaging', 'coreuicomponents',
    'textinputframework', 'windows.storage', 'linkinfo', 'ntshrui', 'cscapi', 'apphelp', 'wldp', 'iertutil', 'secur32', 'sspicli',
    'comctl32', 'opengl32', 'uiautomationcore', 'winspool.drv', 'windowscodecs', 'twinapi.appcore', 'ntmarta', 'dwrite', 'srvcli', 'netutils'];
  const target = path.join(plant, 'setup.exe');
  fs.copyFileSync(exe('1.0.0'), target);
  for (const n of names) fs.copyFileSync(path.join(plant, 'plant.dll'), path.join(plant, n.includes('.drv') ? n : `${n}.dll`));
  // The sample app has no such protection: it shows that the planted files would be loaded.
  const bare = path.join(tmp, 'bare');
  fs.cpSync(plant, bare, { recursive: true });
  fs.copyFileSync(path.join(root, 'target', 'release', 'karasu-sample.exe'), path.join(bare, 'sample.exe'));
  spawnSync(path.join(bare, 'sample.exe'), [], { timeout: 3000 });
  const taken = fs.readdirSync(bare).filter(f => f.endsWith('.loaded'));
  assert.ok(taken.length > 0, 'the planted files do not work');
  console.log('loaded without protection:', taken.length);
  assert.equal(run(target, ['--install', '--silent']).code, 0);
  assert.equal(run(target, ['--shots', path.join(plant, 'shots')]).code, 0);
  assert.deepEqual(fs.readdirSync(plant).filter(f => f.endsWith('.loaded')), []);

  // The user's variables neither crash nor steer it.
  assert.equal(run(target, ['--shots', path.join(plant, 'shots2')], { SLINT_SCALE_FACTOR: 'x', SLINT_BACKEND: 'nothing', WINIT_X: '1' }).code, 0);
  assert.ok(fs.readFileSync(path.join(plant, 'shots', 'install-dark.bmp')).equals(fs.readFileSync(path.join(plant, 'shots2', 'install-dark.bmp'))));

  assert.equal(silent(exe('1.0.0'), '--uninstall'), 18);
  assert.equal(silent(exe('1.0.0'), '--repair'), 18);
  assert.equal(silent(exe('1.0.0')), 2);
  assert.equal(silent(exe('1.0.0'), '--install'), 0);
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
