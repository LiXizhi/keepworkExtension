// Native galleries display six cards per page. At 128 px per frame the decoded
// atlas takes 6 MiB instead of 24 MiB while retaining all 96 source poses.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { createHash, randomUUID } = require('node:crypto');
const { execFileSync } = require('node:child_process');
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
let cache;
function mobileScene(source, sourceDigest) {
  if (!cache) {
    const version = execFileSync('cwebp', ['-version'], { encoding: 'utf8' }).split(/\s/)[0];
    if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error('Unsupported cwebp version output');
    cache = path.resolve(__dirname, '../.tmp/mobile-pet-scenes', version + '-128-q88-a95-m4');
    fs.mkdirSync(cache, { recursive: true });
  }
  const result = path.join(cache, sourceDigest + '.webp');
  const receipt = result + '.sha256';
  if (fs.existsSync(result) && fs.existsSync(receipt) &&
      hash(fs.readFileSync(result)) === fs.readFileSync(receipt, 'utf8').trim()) return result;
  const temp = result + '.' + randomUUID();
  try {
    execFileSync('cwebp', ['-quiet', '-q', '88', '-alpha_q', '95', '-m', '4',
      '-resize', '1536', '1024', source, '-o', temp]);
    const bytes = fs.readFileSync(temp);
    if (bytes.toString('ascii', 12, 16) !== 'VP8X' || (bytes[20] & 0x12) !== 0x10 ||
        bytes.readUIntLE(24, 3) !== 1535 || bytes.readUIntLE(27, 3) !== 1023) {
      throw new Error('Invalid compact work atlas: ' + source);
    }
    fs.writeFileSync(temp + '.sha256', hash(bytes));
    fs.renameSync(temp, result);
    fs.renameSync(temp + '.sha256', receipt);
    return result;
  } finally {
    fs.rmSync(temp, { force: true });
    fs.rmSync(temp + '.sha256', { force: true });
  }
}

module.exports = { mobileScene };
