'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const repoRoot = path.resolve(__dirname, '..');
const manifest = JSON.parse(
  fs.readFileSync(path.join(repoRoot, 'assets/app-icons/manifest.json'), 'utf8')
);

function assertPng(filePath) {
  const bytes = fs.readFileSync(filePath);
  assert.equal(bytes.subarray(0, 8).toString('hex'), '89504e470d0a1a0a', `Expected PNG: ${filePath}`);
  return bytes;
}

test('canonical icon manifest declares 白饭军团 and 6 bundled 大肥鱼 expressions', () => {
  assert.equal(manifest.appName, '白饭军团');
  assert.equal(manifest.defaultPreset, 'default');
  assert.match(manifest.remoteConfigUrl, /^https:\/\//);
  assert.ok(manifest.presets.length >= 6);
  const ids = manifest.presets.map((p) => p.id);
  assert.ok(ids.includes('default'));
  assert.equal(new Set(ids).size, ids.length, 'preset IDs must be unique');
  for (const preset of manifest.presets) {
    assertPng(path.join(repoRoot, 'assets/app-icons', preset.source));
  }
});

test('Android :cloud and :app carry 白饭军团 name, compact WebP/PNG icons, and 6 activity-aliases', () => {
  for (const mod of ['cloud', 'app']) {
    const modRoot = path.join(repoRoot, 'apps/ai-pet-android', mod, 'src/main');
    const xml = fs.readFileSync(path.join(modRoot, 'AndroidManifest.xml'), 'utf8');
    assert.match(xml, /android:icon="@mipmap\/ic_launcher_default"/);
    assert.match(xml, /android:label="@string\/app_name"/);

    const strings = fs.readFileSync(path.join(modRoot, 'res/values/strings.xml'), 'utf8');
    assert.match(strings, /<string name="app_name">白饭军团<\/string>/);

    let enabledAliases = 0;
    for (const preset of manifest.presets) {
      const aliasRegex = new RegExp(
        `<activity-alias[^>]*android:name="${preset.androidAlias.replace('.', '\\.')}"[^>]*>`
      );
      const match = xml.match(aliasRegex);
      assert.ok(match, `${mod} missing alias ${preset.androidAlias}`);
      const isDefault = preset.id === 'default';
      assert.match(
        match[0],
        new RegExp(`android:enabled="${isDefault ? 'true' : 'false'}"`),
        `${mod} alias ${preset.androidAlias} enabled mismatch`
      );
      if (isDefault) enabledAliases += 1;

      const adaptiveXml = path.join(modRoot, 'res/mipmap-anydpi-v26', `${preset.androidMipmap}.xml`);
      assert.ok(fs.existsSync(adaptiveXml), `${mod} missing adaptive xml ${adaptiveXml}`);

      const fgWebp = path.join(modRoot, 'res/drawable-nodpi', `${preset.androidMipmap}_fg.webp`);
      const fgPng = path.join(modRoot, 'res/drawable-nodpi', `${preset.androidMipmap}_fg.png`);
      const fgFile = fs.existsSync(fgWebp) ? fgWebp : fgPng;
      assert.ok(fs.existsSync(fgFile), `${mod} missing foreground for ${preset.id}`);
      assert.ok(
        fs.statSync(fgFile).size < 60 * 1024,
        `${mod} foreground ${preset.id} should stay compact (< 60 KiB)`
      );
    }
    assert.equal(enabledAliases, 1, `${mod} must enable exactly one launcher alias by default`);
  }
});

test('iOS app declares 白饭军团 display name, BundleIcons, Info.plist CFBundleIcons, and Assets.xcassets', () => {
  const xcconfig = fs.readFileSync(
    path.join(repoRoot, 'apps/ai-pet-ios/Config/Development.xcconfig'),
    'utf8'
  );
  assert.match(xcconfig, /^INFOPLIST_KEY_CFBundleDisplayName\s*=\s*白饭军团$/m);

  const infoPlist = fs.readFileSync(
    path.join(repoRoot, 'apps/ai-pet-ios/App/Info.plist'),
    'utf8'
  );
  assert.match(infoPlist, /<key>CFBundlePrimaryIcon<\/key>/);
  assert.match(infoPlist, /<key>CFBundleAlternateIcons<\/key>/);

  for (const preset of manifest.presets) {
    const setDir = path.join(
      repoRoot,
      'apps/ai-pet-ios/App/Assets.xcassets',
      `${preset.iosAssetName}.appiconset`
    );
    const contents = JSON.parse(fs.readFileSync(path.join(setDir, 'Contents.json'), 'utf8'));
    assert.equal(contents.images.length, 1);
    const imgPath = path.join(setDir, contents.images[0].filename);
    const bytes = assertPng(imgPath);
    assert.equal(bytes.readUInt32BE(16), 1024, `${preset.iosAssetName} width must be 1024`);
    assert.equal(bytes.readUInt32BE(20), 1024, `${preset.iosAssetName} height must be 1024`);

    const bundlePng2x = path.join(
      repoRoot,
      'apps/ai-pet-ios/App/BundleIcons',
      `${preset.iosAssetName}60x60@2x.png`
    );
    const bundlePng3x = path.join(
      repoRoot,
      'apps/ai-pet-ios/App/BundleIcons',
      `${preset.iosAssetName}60x60@3x.png`
    );
    assertPng(bundlePng2x);
    assertPng(bundlePng3x);
    if (preset.iosAlternateName) {
      assert.match(infoPlist, new RegExp(`<key>${preset.iosAlternateName}</key>`));
    }
  }
});

test('Desktop app declares 白饭军团 productName/Info.plist and compact runtime expression icons', () => {
  const tauriRoot = path.join(repoRoot, 'apps/aichat-rust/src-tauri');
  const tauriConf = JSON.parse(fs.readFileSync(path.join(tauriRoot, 'tauri.conf.json'), 'utf8'));
  const tauriWinConf = JSON.parse(
    fs.readFileSync(path.join(tauriRoot, 'tauri.windows.conf.json'), 'utf8')
  );
  const infoPlist = fs.readFileSync(path.join(tauriRoot, 'Info.plist'), 'utf8');

  assert.equal(tauriConf.productName, '白饭军团');
  assert.equal(tauriWinConf.productName, '白饭军团');
  assert.match(infoPlist, /<key>CFBundleDisplayName<\/key>\s*<string>白饭军团<\/string>/);

  const icns = fs.readFileSync(path.join(tauriRoot, 'icons/icon.icns'));
  assert.equal(icns.subarray(0, 4).toString('ascii'), 'icns');

  const ico = fs.readFileSync(path.join(tauriRoot, 'icons/icon.ico'));
  assert.equal(ico.readUInt16LE(2), 1);
  assert.ok(ico.readUInt16LE(4) >= 4);

  for (const preset of manifest.presets) {
    const exprFile = path.join(tauriRoot, 'icons', preset.desktopIcon);
    const bytes = assertPng(exprFile);
    assert.ok(bytes.length < 128 * 1024, `Desktop expression ${preset.id} must stay compact`);
  }
});
