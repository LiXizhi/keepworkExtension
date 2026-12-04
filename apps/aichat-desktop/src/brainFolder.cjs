const fs = require('node:fs');
const path = require('node:path');

// The host chooses this fixed location; no renderer-supplied path is accepted.
function defaultBrainFolder(files, parent, prepare = false, desktop = false) {
  const name = desktop ? 'SecondBrain' : 'MyBrain';
  const target = path.join(parent, name);
  if (!prepare) return { path: target, name };
  try {
    const info = fs.lstatSync(target);
    if (info.isSymbolicLink() || !info.isDirectory()) throw new Error(`${name} 已被其他文件或链接占用，请选择其他文件夹`);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    fs.mkdirSync(target, { recursive: !desktop });
  }
  const grant = files.grant(target);
  return desktop ? { ...grant, exists: true, granted: true } : grant;
}
module.exports = { defaultBrainFolder };
