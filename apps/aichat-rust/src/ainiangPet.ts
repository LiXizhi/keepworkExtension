/// <reference types="vite/client" />
import catalogData from '../assets/work-catalog.json';

const manifests = import.meta.glob('../assets/ainiang/*/manifest.json', { eager: true, import: 'default' }) as Record<string, Manifest>;
const images = import.meta.glob(['../assets/ainiang/*/*.png', '../assets/work-actions/*/*.{png,webp}', '../assets/work-scenes/*/*.webp'], { eager: true, query: '?url', import: 'default' }) as Record<string, string>;
export const ainiangIds = ['claude', 'gpt', 'gemini', 'grok', 'qwen', 'kimi', 'glm', 'minimax', 'deepseek'] as const;
type Pose = 'idle' | 'happy' | 'listening' | 'thinking' | 'speaking' | 'sleeping' | 'error';
interface Manifest { width: number; height: number; poster: { path: string }; poses: Record<Pose, { file: { path: string }; frameCount: number; frameDurationMs: number; columns?: number }> }
interface Snapshot { messages?: Array<{ role?: string; text?: string; content?: string }>; effectiveAppearance?: string; preferences?: { appearance?: string }; error?: string; phoneError?: string; dictating?: boolean; busy?: boolean; phoneState?: string; remoteDialogue?: { state?: string } | null; voice?: { active?: boolean; state?: string; muted?: boolean }; petSpeech?: { state?: string } | null; reply?: { thinking?: boolean } | null }
export function ainiangId(appearance?: string): string | undefined { return ainiangIds.find(id => appearance === `ainiang:${id}`); }
const appearanceNames: Record<string, string> = {
  claude: '圣女果 · Claude', gpt: '小龙女 · GPT', gemini: '哈基米 · Gemini',
  grok: '大小姐 · Grok', qwen: '千金金 · Qwen', kimi: '小狐狸 · Kimi',
  glm: '嘎拉吗 · GLM', minimax: '小田螺 · MiniMax', deepseek: '大肥鱼 · DeepSeek',
};
export function ainiangAppearanceName(appearance?: string): string | undefined {
  const id = ainiangId(appearance);
  return id ? `${appearanceNames[id]}（实验外观）` : undefined;
}
export function ainiangPose(state: Snapshot): Pose {
  if (state.error || state.phoneError) return 'error';
  const phase = state.phoneState || state.remoteDialogue?.state || (state.voice?.active ? state.voice.state : '');
  if (phase === 'speaking' || state.petSpeech?.state === 'speaking') return 'speaking';
  if (phase === 'thinking' || phase === 'tool' || state.busy || state.reply?.thinking) return 'thinking';
  if (state.dictating || (phase === 'listening' && !state.voice?.muted)) return 'listening';
  return 'idle';
}
// Match specific deliverables before generic code, design, analysis and writing terms.
const workPatterns: ReadonlyArray<readonly [string, RegExp]> = [
  ['translation', /翻译|译成|译为|译文|中译英|英译中|\btranslat(?:e|ing|ion)\b/i],
  ['review', /代码审[查核阅]|审[查核阅].{0,8}(?:代码|PR)|\b(?:code review|review(?:ing)? (?:this |the |my )?(?:code|pr|pull request|diff))\b/i],
  ['debugging', /调试|排[查错]|修复|修[理改].{0,4}(?:故障|bug)|报错|\b(?:debug(?:ging)?|troubleshoot(?:ing)?|fix(?:ing)? (?:a |this |the )?(?:crash|bug|error))\b/i],
  ['testing', /测试|单测|\b(?:tests?|testing|qa checks?)\b/i],
  ['architecture', /架构|系统设计|数据库设计|\b(?:architecture|architectural|system design)\b/i],
  ['deployment', /部署|持续集成|上线发布|发布上线|\b(?:deploy(?:ment|ing)?|ci\/cd|release pipeline)\b/i],
  ['woodworking', /木工|木作|木雕|木匠|刨木|\b(?:woodwork(?:ing)?|carpentry|joinery)\b/i],
  ['composing', /谱曲|作曲|编曲|写歌|乐谱|旋律|\b(?:compos(?:e|ing) (?:a |some )?(?:song|music|melody)|music composition|songwriting|sheet music|melody)\b/i],
  ['painting', /画画|绘画|插画|画图|绘制|画一|水彩|素描|\b(?:paint(?:ing)?|draw(?:ing)?|illustrat(?:e|ion)|sketch)\b/i],
  ['video', /剪辑|视频|分镜|\b(?:video|storyboard|film edit)\b/i],
  ['slides', /幻灯片|演示文稿|演示稿|\b(?:pptx?|slides?|slide deck|presentation)\b/i],
  ['spreadsheet', /电子表格|表格|工作簿|透视表|\b(?:spreadsheets?|excel|xlsx|pivot table)\b/i],
  ['math', /数学|解题|求导|积分|方程|几何证明|\b(?:math(?:ematics)?|equations?|calculus|integral|algebra)\b/i],
  ['editing', /润色|校对|改写|修订文稿|\b(?:proofread(?:ing)?|copyedit(?:ing)?|rewrite|edit(?:ing)? (?:this |the |my )?(?:draft|text|article|essay))\b/i],
  ['research', /研究|阅读|调研|文献|查阅|查资料|\b(?:research(?:ing)?|literature review|read(?:ing)?)\b/i],
  ['planning', /计划|规划|排期|日程|\b(?:plan(?:ning)?|schedule|itinerary|roadmap)\b/i],
  ['coding', /编程|编码|代码|敲键盘|(?:写|实现|开发).{0,10}(?:程序|脚本|函数|接口|功能|应用)|\b(?:code|coding|programming|implement|script|function|python|javascript|typescript)\b/i],
  ['analysis', /分析|统计|\b(?:analy[sz](?:e|ing)|analysis|statistics)\b/i],
  ['design', /设计|原型|排版|\b(?:design(?:ing)?|prototype|wireframe|layout)\b/i],
  ['writing', /写作|撰写|写.{0,8}(?:文章|邮件|文案|故事|报告|小说)|\b(?:write|writing|draft(?:ing)?|copywriting)\b/i],
];
interface WorkAction { id: string; label: string; cues?: string[] }
const catalog: {
  base: WorkAction[];
  common: WorkAction[];
  roles: Record<string, { actions: WorkAction[] }>;
} = catalogData;

function normalizedCue(text: string): string {
  return text.normalize('NFKC').toLowerCase().replace(/[-_\s]+/g, ' ')
    .replace(/([\u3400-\u9fff]) (?=[a-z0-9])/g, '$1').replace(/([a-z0-9]) (?=[\u3400-\u9fff])/g, '$1').trim();
}

function cueIndex(actions: WorkAction[]) {
  return actions.flatMap(({ id, label, cues }) =>
    [...new Set([label, id, ...(cues ?? [])].map(normalizedCue))].filter(Boolean).map(cue => {
      const literal = cue.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      const start = /^[a-z0-9]/.test(cue) ? '\\b' : '';
      const end = /[a-z0-9]$/.test(cue) ? '\\b' : '';
      return { id, cue, matches: new RegExp(start + literal + end) };
    })
  );
}

// Long concrete phrases win over shorter overlapping terms. Stable ordering
// gives the current character precedence when two categories share a cue.
const baseWorkIds = new Set(catalog.base.map(action => action.id));
const sharedCues = cueIndex([...catalog.common, ...catalog.base]);
const bySpecificity = (a: { cue: string }, b: { cue: string }) => b.cue.length - a.cue.length;
sharedCues.sort(bySpecificity);
const characterCues = new Map(Object.entries(catalog.roles).map(([role, { actions }]) =>
  [role, [...cueIndex(actions), ...sharedCues].sort(bySpecificity)] as const
));
export function classifyPetWork(text: string, characterId?: string): string | undefined {
  const prompt = normalizedCue(text);
  if (!prompt) return undefined;
  const candidates = characterCues.get(characterId ?? '') ?? sharedCues;
  return candidates.find(({ matches }) => matches.test(prompt))?.id ??
    workPatterns.find(([, pattern]) => pattern.test(text))?.[0];
}

function latestUserPrompt(state: Snapshot): string {
  const messages = state.messages ?? [];
  for (let index = messages.length - 1; index >= 0; index--) {
    const message = messages[index];
    if (message.role === 'user') return message.text ?? message.content ?? '';
  }
  return '';
}
export function ainiangFrame(elapsed: number, count: number, duration: number): number { return Math.floor(Math.max(0, elapsed) / duration) % count; }
export interface PetAlphaMask { width: number; height: number; bits: string }
interface BodyBounds { left: number; top: number; width: number; height: number }
// Video-derived posters occupy 41–43% of the square, centered near (50%, 53%).
// Work art fills up to 236px of a 256px tile; preserve its native pixels for zoom.
const workFrameBounds: BodyBounds = { left: 0.27, top: 0.30, width: 0.46, height: 0.46 };
function frameBounds(width: number, height: number): BodyBounds {
  const side = Math.max(width, height);
  const w = width / side, h = height / side;
  return { left: (1 - w) / 2, top: (1 - h) / 2, width: w, height: h };
}
interface HitShape { mask: PetAlphaMask; bounds: BodyBounds }
export function maskContains(mask: PetAlphaMask, x: number, y: number): boolean {
  if (!Number.isFinite(x) || !Number.isFinite(y) || x < 0 || y < 0 || x >= 1 || y >= 1) return false;
  const bit = Math.floor(y * mask.height) * mask.width + Math.floor(x * mask.width);
  return (parseInt(mask.bits[Math.floor(bit / 4)] || '0', 16) & (8 >> (bit % 4))) !== 0;
}

// Decode only bundled, already-verified images. A bounded mask keeps transparent
// pixels out of native hit testing without changing artwork size or quality.
function decodeShapes(image: HTMLImageElement, width: number, height: number, columns: number, count: number, bounds: BodyBounds): Array<HitShape | null> {
  try {
    // At 16 fps a 128-square alpha mask bounds decode and native IPC costs.
    const size = Math.min(count >= 96 ? 128 : 256, Math.max(width, height));
    if (!Number.isInteger(size) || size < 1) return [];
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = size;
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    if (!ctx) return [];
    return Array.from({ length: count }, (_, frame) => {
      ctx.clearRect(0, 0, size, size);
      ctx.drawImage(image, (frame % columns) * width, Math.floor(frame / columns) * height, width, height,
        bounds.left * size, bounds.top * size, bounds.width * size, bounds.height * size);
      const data = ctx.getImageData(0, 0, size, size).data;
      const bytes = new Uint8Array(Math.ceil(size * size / 8));
      let left = size, top = size, right = 0, bottom = 0;
      for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
        const bit = y * size + x;
        if (data[bit * 4 + 3] < 16) continue;
        bytes[bit >> 3] |= 128 >> (bit % 8);
        left = Math.min(left, x); top = Math.min(top, y);
        right = Math.max(right, x + 1); bottom = Math.max(bottom, y + 1);
      }
      if (right <= left || bottom <= top) return null;
      return { mask: { width: size, height: size, bits: Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('') },
        bounds: { left: left / size, top: top / size, width: (right - left) / size, height: (bottom - top) / size } };
    });
  } catch { return []; } // No decoded alpha means no body hit target, never a full-square fallback.
}

export function createAiniangRenderer(art: HTMLElement, setStyle: (key: 'backgroundImage' | 'backgroundSize' | 'backgroundPosition' | 'clipPath', value: string) => void, onShapeChanged?: () => void) {
  const motion = window.matchMedia('(prefers-reduced-motion: reduce)');
  let timer = 0, generation = 0;
  let key = '', disposed = false;
  let nativeHidden = (window as Window & { __aichatPetHidden?: boolean }).__aichatPetHidden === true;
  let current: Snapshot = {};
  let lastWork: { id: string; prompt: string; action?: string } | undefined;
  let shape: HitShape | null = null, anchor: BodyBounds | undefined, anchorId = '';
  let posterBounds: BodyBounds | undefined, crop: BodyBounds | undefined;
  const unionBounds = (bounds: Array<BodyBounds | undefined>): BodyBounds | undefined => {
    const visible = bounds.filter((value): value is BodyBounds => !!value);
    if (!visible.length) return undefined;
    const left = Math.min(...visible.map(value => value.left));
    const top = Math.min(...visible.map(value => value.top));
    return { left, top,
      width: Math.max(...visible.map(value => value.left + value.width)) - left,
      height: Math.max(...visible.map(value => value.top + value.height)) - top };
  };
  const shapes = new Map<string, Array<HitShape | null>>();
  const decoded = (url: string, image: HTMLImageElement, width: number, height: number, columns: number, count: number, bounds = frameBounds(width, height)) => {
    const cached = shapes.get(url);
    if (cached) return cached;
    const result = decodeShapes(image, width, height, columns, count, bounds);
    if (shapes.size >= 8) shapes.delete(shapes.keys().next().value!);
    shapes.set(url, result);
    return result;
  };
  const publish = (value: HitShape | null) => { shape = value; if (!anchor && value) anchor = value.bounds; onShapeChanged?.(); };
  const stop = () => { window.clearTimeout(timer); timer = 0; generation++; };
  // Paths resolve exclusively through the bundled registry, never snapshot URLs.
  const asset = (id: string, path: string) => /^[a-z]+\.png$/.test(path) ? images[`../assets/ainiang/${id}/${path}`] : undefined;
  function update(state: Snapshot): boolean {
    current = state;
    const id = ainiangId(state.effectiveAppearance ?? state.preferences?.appearance);
    const manifest = id && manifests[`../assets/ainiang/${id}/manifest.json`];
    if (!id || !manifest || disposed) { stop(); key = ''; anchor = undefined; anchorId = ''; posterBounds = crop = undefined; publish(null); art.classList.remove('ainiang-art'); setStyle('clipPath', ''); return false; }
    const pose = ainiangPose(state);
    const prompt = pose === 'thinking' ? latestUserPrompt(state) : '';
    if (!prompt) lastWork = undefined;
    else if (lastWork?.id !== id || lastWork.prompt !== prompt) {
      lastWork = { id, prompt, action: classifyPetWork(prompt, id) };
    }
    const work = lastWork?.action;
    const sceneUrl = work && images[`../assets/work-scenes/${id}/${work}.webp`];
    const workUrl = sceneUrl || (work && images[`../assets/work-actions/${id}/${work}.${baseWorkIds.has(work) ? 'png' : 'webp'}`]);
    const next = `${id}:${workUrl ? work : pose}:${document.hidden || nativeHidden}:${motion.matches}`;
    if (next === key) return true;
    stop(); key = next; art.classList.add('ainiang-art');
    if (anchorId !== id) { anchorId = id; anchor = undefined; posterBounds = undefined; }
    crop = posterBounds;
    publish(null);
    const poster = asset(id, manifest.poster.path);
    setStyle('backgroundImage', poster ? `url(${JSON.stringify(poster)})` : '');
    setStyle('clipPath', ''); setStyle('backgroundSize', 'contain'); setStyle('backgroundPosition', 'center');
    if (document.hidden || nativeHidden) return true;
    const ticket = generation;
    let animated = false;
    if (onShapeChanged && poster) {
      const preview = new Image();
      preview.onload = () => {
        if (ticket !== generation || disposed) return;
        const body = decoded(poster, preview, manifest.width, manifest.height, 1, 1)[0] || null;
        anchor = posterBounds = body?.bounds;
        crop = unionBounds([crop, posterBounds]);
        if (!animated) publish(body); else onShapeChanged();
      };
      preview.src = poster;
    }
    if (motion.matches && !workUrl) return true;
    const poseStrip = manifest.poses[pose];
    const strip = sceneUrl ? { frameCount: 96, columns: 12, frameDurationMs: 1000 / 16 } : workUrl ? { frameCount: 4, columns: 4, frameDurationMs: 240 } : poseStrip;
    const url = workUrl || (poseStrip && asset(id, poseStrip.file.path));
    if (!url || !Number.isInteger(strip.frameCount) || strip.frameCount < 1 || !Number.isFinite(strip.frameDurationMs) || strip.frameDurationMs < 16) return true;
    const columns = strip.columns ?? strip.frameCount;
    if (!Number.isInteger(columns) || columns < 1 || columns > strip.frameCount) return true;
    const rows = Math.ceil(strip.frameCount / columns);
    const width = workUrl ? 256 : manifest.width || 1, height = workUrl ? 256 : manifest.height || 1;
    const bounds = workUrl ? workFrameBounds : frameBounds(width, height);
    const { width: frameWidth, height: frameHeight } = bounds;
    const position = (index: number, count: number, size: number, start: number) => {
      const span = 1 - count * size;
      const offset = start - index * size;
      return span === 0 && offset !== 0
        ? `calc(var(--pet-pixels, 112px) * ${offset})`
        : `${span === 0 ? 0 : Number((offset / span * 100).toFixed(10))}%`;
    };
    const preload = new Image();
    preload.onload = () => {
      if (ticket !== generation || disposed) return;
      const frames = onShapeChanged ? decoded(url, preload, width, height, columns, strip.frameCount, bounds) : [];
      crop = unionBounds([posterBounds, ...frames.map(frame => frame?.bounds)]);
      animated = true;
      const started = performance.now();
      const tick = () => {
        if (ticket !== generation || disposed) return;
        const frame = ainiangFrame(performance.now() - started, strip.frameCount, strip.frameDurationMs);
        setStyle('backgroundImage', `url(${JSON.stringify(url)})`);
        setStyle('backgroundSize', `${columns * frameWidth * 100}% ${rows * frameHeight * 100}%`);
        // Clip adjacent atlas rows/columns while preserving the original square-padded footprint.
        setStyle('clipPath', workUrl
          ? `inset(${bounds.top * 100}% ${bounds.left * 100}% ${(1 - bounds.top - frameHeight) * 100}% ${bounds.left * 100}%)`
          : `inset(${(1 - frameHeight) * 50}% ${(1 - frameWidth) * 50}%)`);
        setStyle('backgroundPosition', `${position(frame % columns, columns, frameWidth, bounds.left)} ${position(Math.floor(frame / columns), rows, frameHeight, bounds.top)}`);
        if (onShapeChanged) publish(frames[frame] || null);
        if (!motion.matches) {
          const elapsed = performance.now() - started;
          const nextFrame = Math.floor(elapsed / strip.frameDurationMs) + 1;
          timer = window.setTimeout(tick, Math.ceil(nextFrame * strip.frameDurationMs - elapsed));
        }
      };
      tick();
    };
    preload.src = url;
    return true;
  }
  const refresh = () => update(current);
  const hide = () => { nativeHidden = true; refresh(); };
  const show = () => { nativeHidden = false; refresh(); };
  const dispose = () => { disposed = true; stop(); shape = null; crop = posterBounds = undefined; shapes.clear(); window.removeEventListener('aichat:pet-hidden', hide); window.removeEventListener('aichat:pet-shown', show); document.removeEventListener('visibilitychange', refresh); motion.removeEventListener('change', refresh); window.removeEventListener('pagehide', dispose); };
  window.addEventListener('aichat:pet-hidden', hide); window.addEventListener('aichat:pet-shown', show);
  document.addEventListener('visibilitychange', refresh); motion.addEventListener('change', refresh); window.addEventListener('pagehide', dispose);
  return { update, dispose, bodyBounds: () => anchor, cropBounds: () => crop, hitShape: (): HitShape | null => shape && { mask: shape.mask, bounds: anchor || shape.bounds } };
}
