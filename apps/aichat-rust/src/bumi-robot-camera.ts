import { Channel, invoke } from "@tauri-apps/api/core";

interface RobotCameraMessage {
  image?: string;
  mime?: string;
  status?: string;
  ended?: string;
}

export async function subscribeRobotCamera(
  onFrame: (imageBase64: string, mime?: string) => void,
  onEnded: (reason: string) => void,
  onStatus?: (message: string) => void,
): Promise<{ transport: string; close: () => void }> {
  let stopped = false;
  const options = { streamId: crypto.randomUUID() };
  const frames = new Channel<RobotCameraMessage>();
  frames.onmessage = message => {
    if (stopped) return;
    if (message.ended) onEnded(message.ended);
    else if (message.image) onFrame(message.image, message.mime);
    else if (message.status) onStatus?.(message.status);
  };
  const transport: string = await invoke("bumi_robot_camera", { enabled: true, frames, options });
  function close() {
    if (stopped) return;
    stopped = true;
    frames.onmessage = () => {};
    if (transport === "udp-image") {
      void invoke("bumi_robot_camera", { enabled: false, frames: new Channel(), options }).catch(() => {});
    }
  }
  return { transport, close };
}

export async function openRobotCamera(
  onFrame: (imageBase64: string, mime?: string) => void,
  onEnded: (reason: string) => void,
  onStatus?: (message: string) => void,
): Promise<() => void> {
  return (await subscribeRobotCamera(onFrame, onEnded, onStatus)).close;
}
