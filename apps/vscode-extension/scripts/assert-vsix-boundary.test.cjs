const assert = require('node:assert/strict');
const test = require('node:test');
const { assertEntry } = require('./assert-vsix-boundary.cjs');

test('VSIX boundary rejects native model code and artifacts', () => {
  for (const entry of [
    'extension/node_modules/sherpa-onnx-node/index.js',
    'extension/models/speaker/model.onnx',
    'extension/local-model-runtime/runtime.json',
    'extension/configs/speaker-eres2net-base.yaml',
  ]) {
    assert.throws(() => assertEntry(entry), /forbidden local-model resource/);
  }
  assert.doesNotThrow(() => assertEntry('extension/dist/extension.js'));
});

test('VSIX excludes the desktop pet, Electron and debug symbols but retains PTY binaries', () => {
  for (const entry of [
    'extension/dist/pet-companion/companion.cjs',
    'extension/dist/pet-companion/electron/win32-x64/electron.exe',
    'extension/node_modules/electron/dist/Electron.app/Contents/MacOS/Electron',
    'extension/dist/electron.exe',
    'extension/dist/linux-x64/electron',
    'extension/node_modules/node-pty/prebuilds/win32-arm64/pty.pdb',
    'extension\\node_modules\\node-pty\\build\\Release\\PTY.PDB',
    'extension/native/pty.node.dSYM/Contents/Resources/DWARF/pty.node',
    'extension/native/pty.node.debug',
  ]) {
    assert.throws(() => assertEntry(entry), /forbidden/);
  }
  for (const file of ['pty.node', 'conpty.node', 'conpty.dll', 'winpty-agent.exe']) {
    assert.doesNotThrow(() => assertEntry('extension/node_modules/node-pty/prebuilds/win32-x64/' + file));
  }
  assert.doesNotThrow(() => assertEntry('extension/node_modules/playwright-core/lib/server/electron/loader.js'));
});
