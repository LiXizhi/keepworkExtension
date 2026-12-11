#!/usr/bin/env node
'use strict';

/**
 * Generates installed app icons and bundled multi-expression preset icon sets across:
 *   1. Android :cloud (apps/ai-pet-android/cloud/src/main/res)
 *   2. Android :app   (apps/ai-pet-android/app/src/main/res)
 *   3. iOS            (apps/ai-pet-ios/App/Assets.xcassets)
 *   4. Desktop        (apps/aichat-rust/src-tauri/icons)
 *
 * Usage:
 *   node scripts/generate-app-icons.cjs
 *   node scripts/generate-app-icons.cjs --default path/to/new-feiyu.png
 *   node scripts/generate-app-icons.cjs --preset happy=path/to/feiyu-happy.png
 */

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync } = require('node:child_process');

const repoRoot = path.resolve(__dirname, '..');
const assetsRoot = path.join(repoRoot, 'assets', 'app-icons');
const manifestPath = path.join(assetsRoot, 'manifest.json');

const TAURI_ANDROID_DENSITIES = [
  { name: 'mdpi', icon: 48, fg: 108 },
  { name: 'hdpi', icon: 72, fg: 162 },
  { name: 'xhdpi', icon: 96, fg: 216 },
  { name: 'xxhdpi', icon: 144, fg: 324 },
  { name: 'xxxhdpi', icon: 192, fg: 432 },
];

const WINDOWS_SQUARE_LOGOS = [
  ['Square30x30Logo.png', 30],
  ['Square44x44Logo.png', 44],
  ['Square71x71Logo.png', 71],
  ['Square89x89Logo.png', 89],
  ['Square107x107Logo.png', 107],
  ['Square142x142Logo.png', 142],
  ['Square150x150Logo.png', 150],
  ['Square284x284Logo.png', 284],
  ['Square310x310Logo.png', 310],
  ['StoreLogo.png', 50],
];

const DESKTOP_IOS_LEGACY = [
  ['AppIcon-20x20@1x.png', 20],
  ['AppIcon-20x20@2x.png', 40],
  ['AppIcon-20x20@2x-1.png', 40],
  ['AppIcon-20x20@3x.png', 60],
  ['AppIcon-29x29@1x.png', 29],
  ['AppIcon-29x29@2x.png', 58],
  ['AppIcon-29x29@2x-1.png', 58],
  ['AppIcon-29x29@3x.png', 87],
  ['AppIcon-40x40@1x.png', 40],
  ['AppIcon-40x40@2x.png', 80],
  ['AppIcon-40x40@2x-1.png', 80],
  ['AppIcon-40x40@3x.png', 120],
  ['AppIcon-60x60@2x.png', 120],
  ['AppIcon-60x60@3x.png', 180],
  ['AppIcon-76x76@1x.png', 76],
  ['AppIcon-76x76@2x.png', 152],
  ['AppIcon-83.5x83.5@2x.png', 167],
  ['AppIcon-512@2x.png', 1024],
];

const ICNS_ENTRIES = [
  ['icon_16x16.png', 16],
  ['icon_16x16@2x.png', 32],
  ['icon_32x32.png', 32],
  ['icon_32x32@2x.png', 64],
  ['icon_128x128.png', 128],
  ['icon_128x128@2x.png', 256],
  ['icon_256x256.png', 256],
  ['icon_256x256@2x.png', 512],
  ['icon_512x512.png', 512],
  ['icon_512x512@2x.png', 1024],
];

const SWIFT_RENDERER = `
import Foundation
import AppKit
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers

struct Job: Decodable {
    let source: String
    let output: String
    let size: Int
    let mode: String
    let background: String?
    let contentScale: Double?
    let trimAlpha: Bool?
}

func parseHex(_ hex: String) -> (CGFloat, CGFloat, CGFloat) {
    let clean = hex.trimmingCharacters(in: CharacterSet.alphanumerics.inverted)
    var val: UInt64 = 0xFFFFFF
    Scanner(string: clean).scanHexInt64(&val)
    let r = CGFloat((val >> 16) & 0xFF) / 255.0
    let g = CGFloat((val >> 8) & 0xFF) / 255.0
    let b = CGFloat(val & 0xFF) / 255.0
    return (r, g, b)
}

func loadImage(_ path: String) -> CGImage {
    let url = URL(fileURLWithPath: path)
    guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
          let img = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
        fputs("Failed to load image: \\(path)\\n", stderr)
        exit(1)
    }
    return img
}

func trimTransparent(_ img: CGImage) -> CGImage {
    let w = img.width
    let h = img.height
    let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
    var bytes = [UInt8](repeating: 0, count: w * h * 4)
    guard let ctx = CGContext(
        data: &bytes,
        width: w,
        height: h,
        bitsPerComponent: 8,
        bytesPerRow: w * 4,
        space: colorSpace,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    ) else { return img }
    ctx.draw(img, in: CGRect(x: 0, y: 0, width: w, height: h))
    var minX = w, minY = h, maxX = -1, maxY = -1
    for y in 0..<h {
        for x in 0..<w {
            let a = bytes[(y * w + x) * 4 + 3]
            if a > 12 {
                if x < minX { minX = x }
                if x > maxX { maxX = x }
                if y < minY { minY = y }
                if y > maxY { maxY = y }
            }
        }
    }
    guard maxX >= minX && maxY >= minY else { return img }
    let pad = 2
    let rx = max(0, minX - pad)
    let ry = max(0, minY - pad)
    let rw = min(w - rx, (maxX - minX + 1) + pad * 2)
    let rh = min(h - ry, (maxY - minY + 1) + pad * 2)
    return img.cropping(to: CGRect(x: rx, y: ry, width: rw, height: rh)) ?? img
}

func savePNG(_ image: CGImage, to path: String) {
    let url = URL(fileURLWithPath: path)
    try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    guard let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
        fputs("Failed to create PNG destination: \\(path)\\n", stderr)
        exit(1)
    }
    CGImageDestinationAddImage(dest, image, nil)
    if !CGImageDestinationFinalize(dest) {
        fputs("Failed to write PNG: \\(path)\\n", stderr)
        exit(1)
    }
}

func renderJob(_ job: Job, cache: inout [String: CGImage]) {
    let cacheKey = job.source + (job.trimAlpha == true ? "#trim" : "")
    let src: CGImage
    if let existing = cache[cacheKey] {
        src = existing
    } else {
        let loaded = loadImage(job.source)
        src = (job.trimAlpha == true) ? trimTransparent(loaded) : loaded
        cache[cacheKey] = src
    }

    let size = job.size
    let fSize = CGFloat(size)
    let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
    let isOpaque = (job.mode == "opaque")
    let bitmapInfo = isOpaque
        ? CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue)
        : CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue)

    guard let ctx = CGContext(
        data: nil,
        width: size,
        height: size,
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: colorSpace,
        bitmapInfo: bitmapInfo.rawValue
    ) else {
        fputs("Failed to create CGContext for \\(job.output)\\n", stderr)
        exit(1)
    }

    ctx.interpolationQuality = .high
    ctx.setAllowsAntialiasing(true)
    ctx.setShouldAntialias(true)

    let (br, bg, bb) = parseHex(job.background ?? "#FFFFFF")
    let bgColor = CGColor(colorSpace: colorSpace, components: [br, bg, bb, 1.0])!

    let srcW = CGFloat(src.width)
    let srcH = CGFloat(src.height)
    let aspect = srcW / max(1.0, srcH)

    func drawCentered(in rect: CGRect, insetRatio: CGFloat) {
        let maxW = rect.width * insetRatio
        let maxH = rect.height * insetRatio
        let drawW: CGFloat
        let drawH: CGFloat
        if aspect >= 1.0 {
            drawW = maxW
            drawH = maxW / aspect
        } else {
            drawH = maxH
            drawW = maxH * aspect
        }
        let x = rect.midX - drawW / 2.0
        let y = rect.midY - drawH / 2.0
        ctx.draw(src, in: CGRect(x: x, y: y, width: drawW, height: drawH))
    }

    switch job.mode {
    case "opaque":
        ctx.setFillColor(bgColor)
        ctx.fill(CGRect(x: 0, y: 0, width: fSize, height: fSize))
        let scale = CGFloat(job.contentScale ?? 0.92)
        drawCentered(in: CGRect(x: 0, y: 0, width: fSize, height: fSize), insetRatio: scale)

    case "adaptive_fg":
        ctx.clear(CGRect(x: 0, y: 0, width: fSize, height: fSize))
        let scale = CGFloat(job.contentScale ?? 0.65)
        drawCentered(in: CGRect(x: 0, y: 0, width: fSize, height: fSize), insetRatio: scale)

    case "rounded":
        ctx.clear(CGRect(x: 0, y: 0, width: fSize, height: fSize))
        let margin = fSize * 0.04
        let card = CGRect(x: margin, y: margin, width: fSize - margin * 2, height: fSize - margin * 2)
        let radius = card.width * 0.2237
        let path = CGPath(roundedRect: card, cornerWidth: radius, cornerHeight: radius, transform: nil)
        ctx.saveGState()
        ctx.addPath(path)
        ctx.clip()
        ctx.setFillColor(bgColor)
        ctx.fill(card)
        let scale = CGFloat(job.contentScale ?? 0.92)
        drawCentered(in: card, insetRatio: scale)
        ctx.restoreGState()
        ctx.addPath(path)
        ctx.setStrokeColor(CGColor(colorSpace: colorSpace, components: [0.0, 0.0, 0.0, 0.08])!)
        ctx.setLineWidth(max(1.0, fSize * 0.008))
        ctx.strokePath()

    case "macos":
        ctx.clear(CGRect(x: 0, y: 0, width: fSize, height: fSize))
        let tileSize = fSize * 0.824
        let origin = (fSize - tileSize) / 2.0
        let card = CGRect(x: origin, y: origin, width: tileSize, height: tileSize)
        let radius = tileSize * 0.2237
        let path = CGPath(roundedRect: card, cornerWidth: radius, cornerHeight: radius, transform: nil)

        ctx.saveGState()
        ctx.setShadow(
            offset: CGSize(width: 0, height: -fSize * 0.014),
            blur: fSize * 0.032,
            color: CGColor(colorSpace: colorSpace, components: [0.0, 0.0, 0.0, 0.22])!
        )
        ctx.addPath(path)
        ctx.setFillColor(bgColor)
        ctx.fillPath()
        ctx.restoreGState()

        ctx.saveGState()
        ctx.addPath(path)
        ctx.clip()
        ctx.setFillColor(bgColor)
        ctx.fill(card)
        let scale = CGFloat(job.contentScale ?? 0.93)
        drawCentered(in: card, insetRatio: scale)
        ctx.restoreGState()

        ctx.addPath(path)
        ctx.setStrokeColor(CGColor(colorSpace: colorSpace, components: [0.0, 0.0, 0.0, 0.10])!)
        ctx.setLineWidth(max(1.0, fSize * 0.004))
        ctx.strokePath()

    default:
        fputs("Unknown render mode: \\(job.mode)\\n", stderr)
        exit(1)
    }

    guard let outImg = ctx.makeImage() else {
        fputs("Failed to materialize CGImage for \\(job.output)\\n", stderr)
        exit(1)
    }
    savePNG(outImg, to: job.output)
}

guard CommandLine.arguments.count >= 2 else {
    fputs("Usage: swift renderer.swift jobs.json\\n", stderr)
    exit(1)
}
let jobsData = try Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1]))
let jobs = try JSONDecoder().decode([Job].self, from: jobsData)
var cache: [String: CGImage] = [:]
for job in jobs {
    renderJob(job, cache: &cache)
}
`;

function ensureDir(dir) {
  fs.mkdirSync(dir, { recursive: true });
}

function writeFile(filePath, content) {
  ensureDir(path.dirname(filePath));
  fs.writeFileSync(filePath, content);
}

function hasCwebp() {
  try {
    execFileSync('which', ['cwebp'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

function encodeWebp(pngPath, webpPath) {
  ensureDir(path.dirname(webpPath));
  execFileSync('cwebp', ['-quiet', '-q', '90', '-alpha_q', '95', '-m', '6', pngPath, '-o', webpPath]);
}

function buildIcoFromPngs(entries) {
  const count = entries.length;
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(count, 4);

  const dirEntries = [];
  let offset = 6 + count * 16;
  for (const { size, png } of entries) {
    const entry = Buffer.alloc(16);
    entry.writeUInt8(size >= 256 ? 0 : size, 0);
    entry.writeUInt8(size >= 256 ? 0 : size, 1);
    entry.writeUInt8(0, 2);
    entry.writeUInt8(0, 3);
    entry.writeUInt16LE(1, 4);
    entry.writeUInt16LE(32, 6);
    entry.writeUInt32LE(png.length, 8);
    entry.writeUInt32LE(offset, 12);
    dirEntries.push(entry);
    offset += png.length;
  }

  return Buffer.concat([header, ...dirEntries, ...entries.map((e) => e.png)]);
}

function parseArgs(argv) {
  const overrides = new Map();
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--default' && argv[i + 1]) {
      overrides.set('default', path.resolve(argv[i + 1]));
      i += 1;
    } else if (arg === '--preset' && argv[i + 1]) {
      const pair = argv[i + 1];
      const eq = pair.indexOf('=');
      if (eq <= 0) throw new Error(`Invalid --preset argument (expected id=path): ${pair}`);
      overrides.set(pair.slice(0, eq), path.resolve(pair.slice(eq + 1)));
      i += 1;
    } else if (arg === '--help' || arg === '-h') {
      console.log('Usage: node scripts/generate-app-icons.cjs [--default <image>] [--preset <id>=<image>]');
      process.exit(0);
    }
  }
  return overrides;
}

/**
 * Compact Android icon strategy (minSdk >= 26):
 *   - 1 adaptive foreground (324x324 WebP in drawable-nodpi, ~15-25 KB)
 *   - 1 legacy/round mipmap (144x144 WebP in mipmap-xxhdpi, ~8-15 KB)
 *   - 1 adaptive-icon XML in mipmap-anydpi-v26
 * Total overhead per expression preset: ~25-40 KB!
 */
function writeAndroidIconResources(resRoot, presets, jobs, webpConversions, tmpDir, tag, includeKeepworkAlias) {
  const colorLines = ['<?xml version="1.0" encoding="utf-8"?>', '<resources>'];
  for (const preset of presets) {
    colorLines.push(`    <color name="icon_bg_${preset.id}">${preset.background}</color>`);
  }
  colorLines.push('</resources>', '');
  writeFile(path.join(resRoot, 'values', 'ic_launcher_colors.xml'), colorLines.join('\n'));

  const useWebp = hasCwebp();

  for (const preset of presets) {
    const src = path.join(assetsRoot, preset.source);
    const adaptiveXml = [
      '<?xml version="1.0" encoding="utf-8"?>',
      '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">',
      `    <background android:drawable="@color/icon_bg_${preset.id}"/>`,
      `    <foreground android:drawable="@drawable/${preset.androidMipmap}_fg"/>`,
      '</adaptive-icon>',
      '',
    ].join('\n');
    writeFile(path.join(resRoot, 'mipmap-anydpi-v26', `${preset.androidMipmap}.xml`), adaptiveXml);

    const fgPngTmp = path.join(tmpDir, `${tag}_${preset.id}_fg.png`);
    const fgTarget = path.join(resRoot, 'drawable-nodpi', `${preset.androidMipmap}_fg.${useWebp ? 'webp' : 'png'}`);
    jobs.push({
      source: src,
      output: useWebp ? fgPngTmp : fgTarget,
      size: 324,
      mode: 'adaptive_fg',
      background: preset.background,
      contentScale: preset.foregroundScale || 0.65,
    });
    if (useWebp) webpConversions.push([fgPngTmp, fgTarget]);

    const legacyPngTmp = path.join(tmpDir, `${tag}_${preset.id}_legacy.png`);
    const legacyTarget = path.join(resRoot, 'mipmap-xxhdpi', `${preset.androidMipmap}.${useWebp ? 'webp' : 'png'}`);
    jobs.push({
      source: src,
      output: useWebp ? legacyPngTmp : legacyTarget,
      size: 144,
      mode: 'rounded',
      background: preset.background,
      contentScale: 0.92,
    });
    if (useWebp) webpConversions.push([legacyPngTmp, legacyTarget]);
  }

  if (includeKeepworkAlias) {
    const defaultPreset = presets.find((p) => p.id === 'default') || presets[0];
    const keepworkXml = [
      '<?xml version="1.0" encoding="utf-8"?>',
      '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">',
      `    <background android:drawable="@color/icon_bg_${defaultPreset.id}"/>`,
      `    <foreground android:drawable="@drawable/${defaultPreset.androidMipmap}_fg"/>`,
      '</adaptive-icon>',
      '',
    ].join('\n');
    writeFile(path.join(resRoot, 'mipmap-anydpi-v26', 'keepwork.xml'), keepworkXml);
    jobs.push({
      source: path.join(assetsRoot, defaultPreset.source),
      output: path.join(resRoot, 'drawable-nodpi', 'keepwork_mark.png'),
      size: 256,
      mode: 'rounded',
      background: defaultPreset.background,
      contentScale: 0.92,
    });
  }
}

function writeIosAssets(xcassetsRoot, bundleIconsRoot, presets, jobs) {
  writeFile(
    path.join(xcassetsRoot, 'Contents.json'),
    JSON.stringify({ info: { author: 'xcode', version: 1 } }, null, 2) + '\n'
  );
  ensureDir(bundleIconsRoot);

  for (const preset of presets) {
    const src = path.join(assetsRoot, preset.source);
    const setDir = path.join(xcassetsRoot, `${preset.iosAssetName}.appiconset`);
    const fileName = `${preset.iosAssetName}-1024.png`;
    writeFile(
      path.join(setDir, 'Contents.json'),
      JSON.stringify(
        {
          images: [
            {
              filename: fileName,
              idiom: 'universal',
              platform: 'ios',
              size: '1024x1024',
            },
          ],
          info: { author: 'xcode', version: 1 },
        },
        null,
        2
      ) + '\n'
    );
    jobs.push({
      source: src,
      output: path.join(setDir, fileName),
      size: 1024,
      mode: 'opaque',
      background: preset.background,
      contentScale: 0.92,
    });

    // Bundle-root PNGs referenced by Info.plist CFBundleIcons / CFBundleAlternateIcons
    // (works on iOS 17-26 devices & simulators without requiring actool simulator runtime parity).
    const bundleSizes =
      preset.id === 'default'
        ? [
            [`${preset.iosAssetName}60x60@2x.png`, 120],
            [`${preset.iosAssetName}60x60@3x.png`, 180],
            [`${preset.iosAssetName}76x76@2x.png`, 152],
            [`${preset.iosAssetName}83.5x83.5@2x.png`, 167],
            [`${preset.iosAssetName}1024x1024.png`, 1024],
          ]
        : [
            [`${preset.iosAssetName}60x60@2x.png`, 120],
            [`${preset.iosAssetName}60x60@3x.png`, 180],
            [`${preset.iosAssetName}76x76@2x.png`, 152],
          ];
    for (const [pngName, size] of bundleSizes) {
      jobs.push({
        source: src,
        output: path.join(bundleIconsRoot, pngName),
        size,
        mode: 'opaque',
        background: preset.background,
        contentScale: 0.92,
      });
    }
  }
}

function writeDesktopIcons(desktopIconsRoot, presets, jobs, tmpDir) {
  const defaultPreset = presets.find((p) => p.id === 'default') || presets[0];
  const defaultSrc = path.join(assetsRoot, defaultPreset.source);

  const primarySpecs = [
    ['icon.png', 512, 'macos'],
    ['keepwork-mac.png', 512, 'macos'],
    ['keepwork.png', 256, 'rounded'],
    ['32x32.png', 32, 'rounded'],
    ['64x64.png', 64, 'rounded'],
    ['128x128.png', 128, 'macos'],
    ['128x128@2x.png', 256, 'macos'],
  ];
  for (const [name, size, mode] of primarySpecs) {
    jobs.push({
      source: defaultSrc,
      output: path.join(desktopIconsRoot, name),
      size,
      mode,
      background: defaultPreset.background,
      contentScale: 0.92,
    });
  }

  for (const [name, size] of WINDOWS_SQUARE_LOGOS) {
    jobs.push({
      source: defaultSrc,
      output: path.join(desktopIconsRoot, name),
      size,
      mode: 'rounded',
      background: defaultPreset.background,
      contentScale: 0.92,
    });
  }

  const tauriAndroidRoot = path.join(desktopIconsRoot, 'android');
  writeFile(
    path.join(tauriAndroidRoot, 'values', 'ic_launcher_background.xml'),
    `<?xml version="1.0" encoding="utf-8"?>\n<resources>\n  <color name="ic_launcher_background">${defaultPreset.background}</color>\n</resources>\n`
  );
  for (const d of TAURI_ANDROID_DENSITIES) {
    jobs.push({
      source: defaultSrc,
      output: path.join(tauriAndroidRoot, `mipmap-${d.name}`, 'ic_launcher_foreground.png'),
      size: d.fg,
      mode: 'adaptive_fg',
      background: defaultPreset.background,
      contentScale: defaultPreset.foregroundScale || 0.65,
    });
    for (const fileName of ['ic_launcher.png', 'ic_launcher_round.png']) {
      jobs.push({
        source: defaultSrc,
        output: path.join(tauriAndroidRoot, `mipmap-${d.name}`, fileName),
        size: d.icon,
        mode: 'rounded',
        background: defaultPreset.background,
        contentScale: 0.92,
      });
    }
  }

  for (const [name, size] of DESKTOP_IOS_LEGACY) {
    jobs.push({
      source: defaultSrc,
      output: path.join(desktopIconsRoot, 'ios', name),
      size,
      mode: 'opaque',
      background: defaultPreset.background,
      contentScale: 0.92,
    });
  }

  // Compact 192x192 runtime expression icons (~30-50 KB each) for desktop dynamic Dock/tray switching
  for (const preset of presets) {
    jobs.push({
      source: path.join(assetsRoot, preset.source),
      output: path.join(desktopIconsRoot, preset.desktopIcon),
      size: 192,
      mode: 'macos',
      background: preset.background,
      contentScale: 0.92,
    });
  }

  const iconsetDir = path.join(tmpDir, 'AppIcon.iconset');
  ensureDir(iconsetDir);
  for (const [name, size] of ICNS_ENTRIES) {
    jobs.push({
      source: defaultSrc,
      output: path.join(iconsetDir, name),
      size,
      mode: 'macos',
      background: defaultPreset.background,
      contentScale: 0.93,
    });
  }

  const icoSizes = [16, 24, 32, 48, 64, 128, 256];
  const icoDir = path.join(tmpDir, 'ico');
  ensureDir(icoDir);
  for (const size of icoSizes) {
    jobs.push({
      source: defaultSrc,
      output: path.join(icoDir, `ico_${size}.png`),
      size,
      mode: 'rounded',
      background: defaultPreset.background,
      contentScale: 0.92,
    });
  }

  return { iconsetDir, icoDir, icoSizes };
}

function main() {
  const overrides = parseArgs(process.argv.slice(2));
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'baifan-icons-'));
  try {
    const swiftPath = path.join(tmpDir, 'render.swift');
    fs.writeFileSync(swiftPath, SWIFT_RENDERER);

    if (overrides.size > 0) {
      const copyJobs = [];
      for (const [id, inputPath] of overrides.entries()) {
        const preset = manifest.presets.find((p) => p.id === id);
        if (!preset) {
          throw new Error(`Unknown preset id: ${id} (known: ${manifest.presets.map((p) => p.id).join(', ')})`);
        }
        if (!fs.existsSync(inputPath)) {
          throw new Error(`Input icon file not found: ${inputPath}`);
        }
        copyJobs.push({
          source: inputPath,
          output: path.join(assetsRoot, preset.source),
          size: 1024,
          mode: 'opaque',
          background: preset.background,
          contentScale: 1.0,
        });
      }
      const copyJobsPath = path.join(tmpDir, 'copy-jobs.json');
      fs.writeFileSync(copyJobsPath, JSON.stringify(copyJobs));
      execFileSync('swift', [swiftPath, copyJobsPath], { stdio: 'inherit' });
    }

    for (const preset of manifest.presets) {
      const full = path.join(assetsRoot, preset.source);
      if (!fs.existsSync(full)) {
        throw new Error(`Missing master expression asset: ${full}`);
      }
    }

    const jobs = [];
    const webpConversions = [];
    writeAndroidIconResources(
      path.join(repoRoot, 'apps', 'ai-pet-android', 'cloud', 'src', 'main', 'res'),
      manifest.presets,
      jobs,
      webpConversions,
      tmpDir,
      'cloud',
      true
    );
    writeAndroidIconResources(
      path.join(repoRoot, 'apps', 'ai-pet-android', 'app', 'src', 'main', 'res'),
      manifest.presets,
      jobs,
      webpConversions,
      tmpDir,
      'app',
      false
    );
    writeIosAssets(
      path.join(repoRoot, 'apps', 'ai-pet-ios', 'App', 'Assets.xcassets'),
      path.join(repoRoot, 'apps', 'ai-pet-ios', 'App', 'BundleIcons'),
      manifest.presets,
      jobs
    );
    const desktopIconsRoot = path.join(repoRoot, 'apps', 'aichat-rust', 'src-tauri', 'icons');
    const { iconsetDir, icoDir, icoSizes } = writeDesktopIcons(
      desktopIconsRoot,
      manifest.presets,
      jobs,
      tmpDir
    );

    const jobsPath = path.join(tmpDir, 'jobs.json');
    fs.writeFileSync(jobsPath, JSON.stringify(jobs));
    execFileSync('swift', [swiftPath, jobsPath], { stdio: 'inherit' });

    for (const [pngPath, webpPath] of webpConversions) {
      encodeWebp(pngPath, webpPath);
    }

    const icnsOutput = path.join(desktopIconsRoot, 'icon.icns');
    execFileSync('iconutil', ['-c', 'icns', iconsetDir, '-o', icnsOutput], { stdio: 'inherit' });

    const icoEntries = icoSizes.map((size) => ({
      size,
      png: fs.readFileSync(path.join(icoDir, `ico_${size}.png`)),
    }));
    fs.writeFileSync(path.join(desktopIconsRoot, 'icon.ico'), buildIcoFromPngs(icoEntries));

    console.log(
      `Generated ${jobs.length} renders (${webpConversions.length} WebP) + icon.icns + icon.ico for ${manifest.presets.length} presets (${manifest.appName}).`
    );
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

main();
