// Generate the small catalogue files consumed by the native scene-cache handlers.
const fs = require('node:fs');
const path = require('node:path');
const catalog = require('../apps/aichat-rust/assets/work-catalog.json');
const { buildBaselineManifestV2 } = require('./prepare-cloud-pet-animations.cjs');
const names = {claude:'圣女果 · Claude', gpt:'小龙女 · GPT', gemini:'哈基米 · Gemini', grok:'大小姐 · Grok', qwen:'千金金 · Qwen', kimi:'小狐狸 · Kimi', glm:'嘎拉吗 · GLM', minimax:'小田螺 · MiniMax', deepseek:'大肥鱼 · DeepSeek'};
const origins = {android:'https://pet-cache.keepwork.invalid', ios:'kwpet://cache'};

function prepare(output, platform, manifest) {
  if (!Object.hasOwn(origins, platform)) throw new Error('Choose ios or android');
  fs.mkdirSync(output, {recursive:true});
  const docs = path.join(output, 'docs');
  const allowedDocs = ['scene-cloud.json', 'work-actions.html', 'pet-manifest-v2.json'];
  if (fs.readdirSync(output).some(name => name !== 'docs') ||
      fs.existsSync(docs) && fs.readdirSync(docs).some(name => !allowedDocs.includes(name))) {
    throw new Error('Use a dedicated cloud gallery directory without offline artwork');
  }
  const data = {}, urls = {};
  for (const [id, role] of Object.entries(catalog.roles)) {
    const actions = [...catalog.base, ...catalog.common, ...role.actions].map(({label,id:action,cues=[]}) => {
      const item = manifest[id+'/'+action];
      if (!item || !/^[a-f0-9]{64}$/.test(item.sha256) || new URL(item.url).protocol !== 'https:') throw new Error('Invalid cloud entry '+id+'/'+action);
      urls[item.sha256] = item.url;
      return {label, id:action, cues, hash:item.sha256};
    });
    data[id] = {name:names[id], actions};
  }
  if (Object.keys(urls).length !== 900 || Object.keys(manifest).length !== 900) throw new Error('Expected 900 distinct scenes');
  const template = platform === 'android'
    ? '../apps/ai-pet-android/cloud/gallery/portrait.html'
    : '../apps/ai-pet-mobile-rust/gallery/work-actions.html';
  const html = fs.readFileSync(path.join(__dirname, template), 'utf8')
    .replace('__SHARED_COUNT__', String(catalog.base.length + catalog.common.length))
    .replaceAll('__CACHE_ORIGIN__', origins[platform]).replace('__SCENE_DATA__', () => JSON.stringify(data).replace(/</g,'\\u003c'));
  fs.mkdirSync(docs, {recursive:true});
  fs.writeFileSync(path.join(docs,'scene-cloud.json'), JSON.stringify(urls));
  fs.writeFileSync(path.join(docs,'work-actions.html'), html);
  if (platform === 'android') {
    const v2 = buildBaselineManifestV2({ legacyManifest: manifest, catalog });
    fs.writeFileSync(path.join(docs, 'pet-manifest-v2.json'), JSON.stringify(v2));
  }
}
module.exports = {prepare};
if (require.main === module) {
  const [output, platform] = process.argv.slice(2);
  prepare(output, platform, require('./pet-scene-cloud.json'));
}
