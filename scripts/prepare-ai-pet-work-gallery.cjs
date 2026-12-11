// Export the self-contained gallery for native packaging. The source application
// stays out of both mobile runtimes. Work scenes are resized for phone memory budgets after digest verification.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { randomUUID } = require('node:crypto');
const { execFileSync } = require('node:child_process');
const { mobileScene } = require('./mobile-work-scene.cjs');
const desktop = path.resolve(__dirname, '../apps/aichat-rust');
const { verifyWorkActions, verifyWorkScenes } = require(path.join(desktop, 'scripts/check-ainiang-assets.cjs'));

function exportGallery(output) {
  const { strips } = verifyWorkActions();
  execFileSync(process.execPath, [path.join(desktop, 'scripts/sync-work-gallery.cjs'), '--check']);
  const scenes = verifyWorkScenes();
  const pins = require(path.join(desktop, 'scripts/work-scene-digests.json'));
  const longSources = new Map(scenes.map(file => [path.join('assets/work-scenes', file), pins[file]]));
  const relativeFiles = ['docs/work-actions.html', ...longSources.keys()];
  const retired = [];
  const art = 'assets/work-actions';
  for (const character of fs.readdirSync(path.join(desktop, art))) {
    for (const name of fs.readdirSync(path.join(desktop, art, character))) {
      const file = path.join(art, character, name);
      if (Object.hasOwn(pins, character + '/' + path.parse(name).name + '.webp')) retired.push(file);
      else relativeFiles.push(file);
    }
  }
  fs.mkdirSync(output, { recursive: true });
  const destination = fs.realpathSync(output);
  const source = fs.realpathSync(desktop);
  if (destination === source || destination.startsWith(source + path.sep)) {
    throw new Error('The export directory must be outside the desktop application.');
  }
  const allowed = new Set([...relativeFiles, ...retired]);
  const directories = new Set([...allowed].flatMap(file => {
    const parents = [];
    for (let dir = path.dirname(file); dir !== '.'; dir = path.dirname(dir)) parents.push(dir);
    return parents;
  }));
  function inspect(dir) {
    for (const entry of fs.readdirSync(path.join(destination, dir), { withFileTypes: true })) {
      const relative = path.join(dir, entry.name);
      if (entry.isDirectory() && directories.has(relative)) inspect(relative);
      else if (!entry.isFile() || !allowed.has(relative)) throw new Error('Use a dedicated gallery output directory: ' + relative);
    }
  }
  inspect('');
  for (const file of relativeFiles) {
    let from = path.join(source, file);
    if (longSources.has(file)) from = mobileScene(from, longSources.get(file));
    const to = path.join(destination, file);
    if (fs.existsSync(to) && fs.readFileSync(from).equals(fs.readFileSync(to))) continue;
    fs.mkdirSync(path.dirname(to), { recursive: true });
    const temp = to + '.' + randomUUID() + '.tmp';
    try {
      fs.copyFileSync(from, temp, fs.constants.COPYFILE_FICLONE);
      fs.renameSync(temp, to);
    } finally {
      fs.rmSync(temp, { force: true });
    }
  }
  // An incremental build can contain old short strips. Remove only known,
  // byte-identical generated copies whose replacement has been staged.
  for (const file of retired) {
    const old = path.join(destination, file);
    if (!fs.existsSync(old)) continue;
    if (!fs.readFileSync(old).equals(fs.readFileSync(path.join(source, file)))) {
      throw new Error('Unexpected contents in old gallery export: ' + file);
    }
    fs.unlinkSync(old);
  }
  console.log('Prepared ' + strips + ' work animations in ' + destination);
}

if (process.argv.length !== 3) throw new Error('Usage: node scripts/prepare-ai-pet-work-gallery.cjs <output-directory>');
exportGallery(path.resolve(process.argv[2]));
