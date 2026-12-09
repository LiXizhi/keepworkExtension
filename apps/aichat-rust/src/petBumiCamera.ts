import { subscribeRobotCamera } from "./bumi-wifi";

interface CameraAttempt {
  close?: () => void;
}

export function installPetBumiCamera(onLayout: () => void) {
  const preview = document.getElementById("bumi-camera-preview")!;
  const image = document.getElementById("bumi-camera-image") as HTMLImageElement;
  const status = document.getElementById("bumi-camera-status")!;
  const handle = document.getElementById("bumi-camera-resize") as HTMLButtonElement;
  const toggle = document.getElementById("bumi-camera-toggle") as HTMLButtonElement;
  const minWidth = 144;
  const maxWidth = 480;
  let preferredWidth = 220;
  let anchor: { left: number; top: number; petSize: number } | undefined;
  let drag: { id: number; x: number; width: number; side: "left" | "right" } | undefined;
  let attempt: CameraAttempt | undefined;
  let timer: number | undefined;
  let enabled = false;
  let petHidden = false;
  let opening = false;

  function room(side: "left" | "right") {
    if (!anchor) return 0;
    return side === "left" ? anchor.left - 16 : window.innerWidth - anchor.left - anchor.petSize - 16;
  }

  function fitWidth(width: number, side: "left" | "right") {
    const limit = Math.max(0, Math.min(maxWidth, room(side), (window.innerHeight - 12) * 16 / 9));
    return Math.max(Math.min(minWidth, limit), Math.min(width, limit));
  }

  function layout() {
    if (!anchor) return;
    const { left, top, petSize } = anchor;
    const right = room("right");
    const side = drag?.side ?? (right >= preferredWidth || right >= room("left") ? "right" : "left");
    const width = fitWidth(preferredWidth, side);
    const height = width * 9 / 16;
    const x = side === "right" ? left + petSize + 10 : left - 10 - width;
    const y = Math.max(6, Math.min(top + (petSize - height) / 2, window.innerHeight - height - 6));
    preview.dataset.side = side;
    preview.style.width = `${width}px`;
    preview.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    handle.hidden = width < 22;
    onLayout();
  }

  function endResize() {
    const current = drag;
    if (!current) return;
    drag = undefined;
    if (handle.hasPointerCapture(current.id)) handle.releasePointerCapture(current.id);
  }

  handle.addEventListener("pointerdown", event => {
    if (event.button !== 0 || event.ctrlKey || drag || !anchor) return;
    event.preventDefault();
    const side = preview.dataset.side === "left" ? "left" : "right";
    drag = { id: event.pointerId, x: event.clientX, width: preview.offsetWidth, side };
    handle.setPointerCapture(event.pointerId);
  });
  handle.addEventListener("pointermove", event => {
    if (!drag || event.pointerId !== drag.id) return;
    const delta = (event.clientX - drag.x) * (drag.side === "right" ? 1 : -1);
    preferredWidth = fitWidth(drag.width + delta, drag.side);
    layout();
  });
  handle.addEventListener("lostpointercapture", endResize);
  handle.addEventListener("keydown", event => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    const step = event.key === "ArrowRight" ? 24 : -24;
    preferredWidth = Math.max(minWidth, Math.min(maxWidth, preview.offsetWidth + step));
    layout();
  });
  window.addEventListener("blur", endResize);

  function waiting(message: string) {
    image.hidden = true;
    image.removeAttribute("src");
    status.hidden = false;
    status.textContent = message;
  }

  function retry() {
    window.clearTimeout(timer);
    if (canShow()) timer = window.setTimeout(start, 2500);
  }

  function canShow() {
    return enabled && !petHidden && !document.hidden;
  }

  function setPreviewHidden(hidden: boolean) {
    if (preview.hidden === hidden) return;
    preview.hidden = hidden;
    onLayout();
  }

  async function start() {
    if (!canShow() || attempt) return;
    if (preview.hidden) waiting("正在等待 Bumi 画面…");
    setPreviewHidden(false);
    if (opening) return;
    const current: CameraAttempt = {};
    attempt = current;
    opening = true;
    try {
      const subscription = await subscribeRobotCamera(
        (frame, mime) => {
          if (attempt !== current || (mime !== "image/jpeg" && mime !== "image/png" && mime !== "image/webp")) return;
          image.src = `data:${mime};base64,${frame}`;
          image.hidden = false;
          status.hidden = true;
        },
        reason => {
          if (attempt !== current) return;
          waiting(reason);
          attempt = undefined;
          current.close?.();
          retry();
        },
        message => { if (attempt === current) waiting(message); },
      );
      if (attempt !== current) {
        subscription.close();
        retry();
        return;
      }
      const { transport, close } = subscription;
      setPreviewHidden(transport === "hidden");
      if (transport === "udp-image") {
        current.close = close;
        if (image.hidden && !status.textContent) waiting("正在等待 Bumi 画面…");
        return;
      }
      close();
      waiting(transport === "wifi-required" ? "通过 Wi-Fi 连接 Bumi 以查看画面" : "等待连接 Bumi");
    } catch {
      if (attempt !== current) {
        retry();
        return;
      }
      waiting("暂时无法开启 Bumi 内置摄像头");
    } finally {
      opening = false;
    }
    attempt = undefined;
    retry();
  }

  function stop() {
    endResize();
    const current = attempt;
    attempt = undefined;
    current?.close?.();
    window.clearTimeout(timer);
    waiting("");
    setPreviewHidden(true);
  }

  function resume() {
    petHidden = false;
    window.clearTimeout(timer);
    void start();
  }
  toggle.hidden = false;
  toggle.addEventListener("click", () => {
    enabled = !enabled;
    toggle.setAttribute("aria-pressed", String(enabled));
    toggle.title = enabled ? "隐藏 Bumi 视频" : "显示 Bumi 视频";
    if (enabled) void start();
    else stop();
  });
  window.addEventListener("aichat:pet-hidden", () => { petHidden = true; stop(); });
  window.addEventListener("aichat:pet-shown", resume);
  window.addEventListener("pagehide", stop);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) stop();
    else void start();
  });

  return {
    isEnabled: () => enabled,
    position(left: number, top: number, petSize: number) {
      anchor = { left, top, petSize };
      layout();
    },
  };
}
