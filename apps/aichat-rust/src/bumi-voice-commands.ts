import type { Gesture, RemoteSample } from "./bumi-control-types";
import { parseCountedWalk, parseEmbodiedTask, walkIntentCandidate, type CountedWalk, type EmbodiedDirection } from "./bumi-embodied";

export type StepDirection = EmbodiedDirection | "strafeLeft" | "strafeRight";
export type SpokenWalkIntent = { walkText: string; expected: CountedWalk };

export function isForwardStepPrompt(text: string) {
  return /^向前走一步[。！!.]*$/u.test(text.trim());
}

interface SpokenSteps {
  step?: StepDirection;
  walk?: CountedWalk;
  hint?: string;
  intent?: SpokenWalkIntent;
}
const singleSteps: [RegExp, StepDirection][] = [
  [/^(?:向|往)?左移[一1]步$/u, "strafeLeft"],
  [/^(?:向|往)?右移[一1]步$/u, "strafeRight"],
  [/^(?:向|往)?左转[一1]下$/u, "left"],
  [/^(?:向|往)?右转[一1]下$/u, "right"],
];

export function parseSpokenSteps(phrase: string): SpokenSteps {
  const walk = parseCountedWalk(phrase);
  if (typeof walk === "string") return { hint: walk };
  if (walk) return walk.count === 1 ? { step: walk.direction } : { walk };
  const step = singleSteps.find(([pattern]) => pattern.test(phrase))?.[1];
  if (step) return { step };
  const expected = walkIntentCandidate(phrase);
  return expected ? { intent: { walkText: phrase, expected } } : {};
}

// Only complete, single imperatives are executable. Questions, negations and
// compound requests must not accidentally turn into a physical action.
export function isStopCommand(sentence: string) {
  const phrase = sentence.trim().replace(/[。！!]+$/u, "");
  return /^(?:(?:请|先|马上|立即|赶快)\s*)*(?:停下来|停下|停止移动|停止跟随|停止行走|停止|停|别走了|不要走了|取消导航)(?:吧|一下)?(?:$|[，,。！!])/u.test(phrase);
}

export function withoutAddress(raw: string) {
  return raw.trim().replace(/^(?:(?:小布米|布米|Bumi|机器人)[，,：:\s]*)?(?:请你|请)?/iu, "").trim();
}
export function commandSentence(raw: string) {
  return withoutAddress(raw).replace(/[。！!.\s]+$/u, "");
}
export function observationRequest(sentence: string): string | undefined {
  return /^(?:只(?:看(?:看|一下)?|识别(?:一下)?)|看一看|看看|看一下|识别(?:一下)?)\s*[：:]?\s*(.*)$/u.exec(sentence)?.[1].trim();
}
export function inspectionTarget(raw: string): string {
  const sentence = commandSentence(raw);
  if (isStopCommand(sentence)) return "";
  return observationRequest(sentence) ?? parseEmbodiedTask(sentence)?.target ?? sentence;
}
export function normalizeVoice(raw: string) {
  return raw.trim().replace(/[。！？!?,，.\s]/g, "");
}

export function remoteVoiceExamples(snapshot: {
  remoteVoiceGestures?: boolean;
  guidedMotionVersion?: number;
  sceneWalkPathVersion?: number;
  remoteVoiceStepDirections?: boolean;
  sceneVisionVersion?: number;
  sceneInspectionVersion?: number;
}, gestureNames: Iterable<string>) {
  const gestures = snapshot.remoteVoiceGestures === true ? [...gestureNames] : ["跳舞"];
  const steps = snapshot.guidedMotionVersion === 1 ? ["向前走一步", "向左转一下"] : [];
  if (snapshot.sceneWalkPathVersion === 1) steps.push("往后走两步");
  if (steps.length && snapshot.remoteVoiceStepDirections === true) steps.push("后退一步", "向右移一步");
  const classroomExample = snapshot.sceneVisionVersion === 1 ? ["走到讲台旁边", "跟着靠门的人"] : [];
  if (snapshot.sceneInspectionVersion === 1) classroomExample.unshift("看看垃圾桶");
  return [...steps, ...gestures, ...classroomExample, "停止"].map(name => `“${name}”`).join("、");
}

export const spokenGestures = new Map<string, Gesture>([
  ["跳舞", "dance"], ["挥手", "wave"], ["握手", "handshake"], ["握个手", "handshake"], ["欢呼", "cheer"],
]);

export function currentVoiceSample(sample: RemoteSample, timeoutMs: number) {
  return Math.abs(Date.now() - sample.sampledAt) <= timeoutMs;
}

export const remoteVoiceStatusText = new Map([
  ["scanning", "正在查找小米遥控器…"],
  ["connecting", "正在连接遥控器麦克风…"],
  ["pairing", "正在配对小米遥控器…"],
  ["reconnecting", "正在重新连接遥控器麦克风…"],
  ["sleeping", "遥控器已休眠，请按语音键唤醒。"],
  ["ready", "遥控器麦克风已就绪。"],
  ["preparing-microphone", "正在准备遥控器麦克风…"],
  ["recording", "遥控器正在录音，说完请松开语音键。"],
  ["transcribing", "正在识别遥控器语音…"],
  ["no-audio", "未收到遥控器音频，请按住语音键说话。"],
  ["no-speech", "没有识别到口令文字，请重试。"],
  ["audio-too-short", "录音太短，请按住语音键说完再松手。"],
  ["silent-audio", "录音音量过低，请靠近遥控器麦克风。"],
  ["waiting-selection", "请在「编辑 → 遥控器语音输入」选择遥控器。"],
  ["waiting-paired", "请在系统蓝牙设置中配对小米遥控器。"],
  ["busy", "正在识别上一段，请稍后再按语音键。"],
]);
