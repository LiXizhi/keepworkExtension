import type { TeacherKeys } from "./petClassroom";
import type { PetSpeechProgress } from "./petNarration";

interface PetOption {
  icon?: string;
  text: string;
}

export interface PetReply {
  requestId?: string;
  speechText?: string;
  text?: string;
  thinking?: boolean;
  immediate?: boolean;
  options?: PetOption[];
}

interface PetPersona {
  name: string;
  channels: string[];
}

interface PetExitPrompt {
  id: string;
  loading?: boolean;
  unavailable?: boolean;
  sharedRuntime?: boolean;
  personas: PetPersona[];
}

interface PetPermissionPrompt {
  id: string;
  client: string;
}

export interface PetSpeech {
  requestId: string;
  state: "waiting" | "speaking" | "paused" | "ended" | "unavailable";
  text?: string;
  progress?: PetSpeechProgress;
}

type PhoneCaption = { role: "user" | "assistant"; text: string };

export interface PetSnapshot {
  version?: number;
  context?: string;
  expanded?: boolean;
  petLeft?: number;
  petTop?: number;
  petPixels?: number;
  hitRegionsEpoch?: number;
  dragging?: boolean;
  dragId?: number;
  dragMoved?: boolean;
  nativeDragTracking?: boolean;
  preferences?: { appearance?: string; scale?: number };
  pet?: {
    artReady?: boolean;
    name?: string;
    imageData?: string;
    sheetUrl?: string;
    bgSize?: string;
    bgPos?: string;
  };
  target?: "persona" | "session" | string;
  title?: string;
  folder?: string;
  skill?: string;
  dictating?: boolean;
  voice?: { active?: boolean; muted?: boolean; state?: string };
  busy?: boolean;
  attention?: string;
  error?: string;
  draft?: string;
  ready?: boolean;
  richDraft?: boolean;
  canCall?: boolean;
  callUnavailableReason?: string;
  reply?: PetReply | null;
  petReplyPresentationVersion?: number;
  petStreamingSpeechVersion?: number;
  petSpeech?: PetSpeech | null;
  remoteNarrationToken?: string | null;
  remoteNarrationPaused?: boolean;
  remoteNarrationProgress?: PetSpeechProgress | null;
  remoteDialogue?: { id?: string; state?: string; caption?: PhoneCaption } | null;
  phoneCaption?: PhoneCaption | null;
  petStopOnlyCallVersion?: number;
  phoneState?: string;
  phoneActivity?: "tool";
  phoneError?: string;
  sentRequestId?: string;
  exitPrompt?: PetExitPrompt | null;
  permission?: PetPermissionPrompt | null;
  classroomRecording?: { enabled?: boolean; phase?: string; error?: string } | null;
  compactVoice?: boolean;
  classroomTeaching?: boolean;
  teacherKeys?: TeacherKeys;
}
