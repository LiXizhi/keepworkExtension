// Embed the catalogs so the gallery also opens directly via file://.
const fs = require('node:fs');
const path = require('node:path');
const app = path.resolve(__dirname, '..');
const gallery = path.join(app, 'docs/work-actions.html');
const catalog = require('../assets/work-catalog.json');
const pins = require('./work-scene-digests.json');
const html = fs.readFileSync(gallery, 'utf8');
function embed(content, id, value) {
  const slot = new RegExp('(<script id="' + id + '" type="application/json">)[\\s\\S]*?(</script>)');
  if (!slot.test(content)) throw new Error('Missing offline gallery data: ' + id);
  const data = JSON.stringify(value).replace(/</g, '\\u003c');
  return content.replace(slot, (_, open, close) => open + data + close);
}
const scenes = Object.keys(pins).sort().map(file => file.slice(0, -5));
const synced = embed(embed(html, 'work-catalog', catalog), 'work-scenes', scenes);
if (process.argv.includes('--check')) {
  if (synced !== html) throw new Error('Run node scripts/sync-work-gallery.cjs to update the gallery');
} else if (synced !== html) {
  fs.writeFileSync(gallery, synced);
}
