import { openRobotCamera } from "./bumi-robot-camera";
import { ROBOT_CAMERA_ID, prefersRobotCamera, paintExternalFrame, classroomJpeg, projectPoint, solveHomography, validFloorQuad, type FloorQuad, type Point2D } from "./bumi-vision";

interface Room { roomWidth: number; roomDepth: number }
interface ReferenceRect { left: number; front: number; width: number; depth: number }
interface StartPose { x: number; z: number; yaw: number }
interface SyncPose extends StartPose { reconfigured?: true }
type LocateRobot = (imageDataUrl: string) => Promise<{ robot?: Point2D; headingPoint?: Point2D; reason?: string }>;
interface FloorReference extends Room {
  deviceId: string;
  videoWidth: number;
  videoHeight: number;
  corners: FloorQuad;
  region: ReferenceRect;
}
const referenceKey = "keepwork.bumi-classroom.camera-floor.v1";

function readReference(room: Room): FloorReference | undefined {
  try {
    const ref = JSON.parse(window.localStorage.getItem(referenceKey) || "null");
    if (!ref || ref.roomDepth !== room.roomDepth || ref.roomWidth !== room.roomWidth ||
        typeof ref.deviceId !== "string" || !ref.deviceId || !Number.isInteger(ref.videoWidth) ||
        !Number.isInteger(ref.videoHeight) || !Array.isArray(ref.corners) || ref.corners.length !== 4) return;
    cameraFloorPose(ref.corners, room, ref.region);
    return ref;
  } catch { return; }
}

/** A changed camera or floor map requires a new physical/virtual baseline. */
export function cameraReferenceFingerprint(room: Room): string {
  const reference = readReference(room);
  return reference ? JSON.stringify(reference) : "";
}

const unitFloor: FloorQuad = [{ x: 0, y: 0 }, { x: 1, y: 0 }, { x: 1, y: 1 }, { x: 0, y: 1 }];
const marks = ["左前角", "右前角", "右后角", "左后角", "小布米双脚之间的地面", "小布米正前方的地面"];

function floorTransform(points: readonly Point2D[]) {
  const quad = points.slice(0, 4) as FloorQuad;
  if (quad.length !== 4) throw new Error("请先标出四个地面参照点。");
  const transform = validFloorQuad(quad) && solveHomography(quad, unitFloor);
  if (!transform) throw new Error("四个角需要围成清晰的地面区域。请检查顺序，或重新拍照。");
  return transform;
}

// The front wall is at -Z. A robot facing +Z has yaw 0 in the simulator.
export function cameraFloorPose(points: readonly Point2D[], room: Room, rect: ReferenceRect): StartPose | null {
  const { left, front, width, depth } = rect;
  if (![room.roomWidth, room.roomDepth, left, front, width, depth].every(Number.isFinite)
      || left < 0 || front < 0 || width <= 0 || depth <= 0
      || left + width > room.roomWidth + 1e-8 || front + depth > room.roomDepth + 1e-8) {
    throw new Error("请填写教室范围内的参照区域，宽度和进深都须大于零。");
  }
  if (points.some(p => !Number.isFinite(p.x) || !Number.isFinite(p.y) ||
    p.x < 0 || p.x > 1 || p.y < 0 || p.y > 1)) throw new Error("请点击照片内的位置。");
  if (points.length < 4) return null;
  const transform = floorTransform(points);
  const project = (point: Point2D) => {
    const p = projectPoint(transform, point);
    if (!p || !Number.isFinite(p.x) || !Number.isFinite(p.y) ||
        p.x < -1e-8 || p.x > 1 + 1e-8 || p.y < -1e-8 || p.y > 1 + 1e-8) {
      throw new Error("请在已标出的地面区域内选点。");
    }
    return { x: left + width * p.x - room.roomWidth / 2, z: front + depth * p.y - room.roomDepth / 2 };
  };
  if (points.length < 5) return null;
  const feet = project(points[4]);
  if (points.length < 6) return null;
  const heading = project(points[5]);
  const dx = heading.x - feet.x, dz = heading.z - feet.z;
  if (Math.hypot(dx, dz) < 0.025) throw new Error("朝向点太靠近双脚，请沿机身正前方选一个更远的地面点。");
  return { ...feet, yaw: Math.atan2(dx, dz) };
}

function paintPhoto(canvas: HTMLCanvasElement, photo: HTMLCanvasElement, points: readonly Point2D[]) {
  const ctx = canvas.getContext("2d")!;
  ctx.drawImage(photo, 0, 0);
  const radius = Math.max(7, Math.min(canvas.width, canvas.height) * 0.019);
  const pixels = points.map(p => ({ x: p.x * canvas.width, y: p.y * canvas.height }));
  ctx.lineWidth = radius * 0.33;
  ctx.strokeStyle = "#12cbb8";
  ctx.beginPath();
  pixels.slice(0, 4).forEach((p, i) => i === 0 ? ctx.moveTo(p.x, p.y) : ctx.lineTo(p.x, p.y));
  if (pixels.length >= 4) ctx.closePath();
  ctx.stroke();
  if (pixels.length === 6) {
    ctx.strokeStyle = "#ffc928";
    ctx.beginPath();
    ctx.moveTo(pixels[4].x, pixels[4].y);
    ctx.lineTo(pixels[5].x, pixels[5].y);
    ctx.stroke();
  }
  ctx.font = "bold " + Math.round(radius * 1.45) + "px sans-serif";
  ctx.textBaseline = "middle";
  ctx.textAlign = "center";
  pixels.forEach(({ x, y }, i) => {
    ctx.beginPath();
    ctx.arc(x, y, radius, 0, 2 * Math.PI);
    ctx.fillStyle = i < 4 ? "#075d54" : "#734100";
    ctx.fill();
    ctx.lineWidth = radius * 0.17;
    ctx.strokeStyle = "white";
    ctx.stroke();
    ctx.fillStyle = "white";
    ctx.fillText(String(i + 1), x, y);
  });
}

/** A trusted top-level button starts the live preview. Only the pose leaves the dialog. */
export function captureStartPose(room: Room, signal: AbortSignal): Promise<StartPose | null> {
  return cameraDialog(room, signal);
}

/** Called by the classroom shell's Sync button. Each sync uses a newly opened camera frame. */
export function syncStartPose(room: Room, signal: AbortSignal, locate: LocateRobot, forceSetup = false): Promise<SyncPose | null> {
  return cameraDialog(room, signal, locate, forceSetup);
}

function cameraDialog(room: Room, signal: AbortSignal, locate?: LocateRobot, forceSetup = false): Promise<SyncPose | null> {
  if (signal.aborted) return Promise.resolve(null);
  const dialog = document.createElement("dialog");
  dialog.id = "bumi-start-camera";
  dialog.setAttribute("aria-labelledby", "bumi-start-camera-title");
  dialog.innerHTML = `
    <h2 id="bumi-start-camera-title">${locate ? "同步 Bumi" : "摄像头校准"}</h2>
    <p>${locate ? "将摄像头固定并让 Bumi 站稳。首次标出地面四角后，每次同步会拍一张新照片交给 Keepwork 视觉服务识别双脚位置和朝向。" : "让小布米保持静止，拍到双脚和地面参照区的四个角。内置摄像头朝前，若看不到双脚，请切换到外置摄像头。"}</p>
    <details>
      <summary>地面参照区（默认整个教室）</summary>
      <p>四角无法同时入镜时，可用与墙平行的地垫或地砖矩形。按虚拟教室的场景单位填写尺寸和位置。面向黑板时，黑板一侧为前。</p>
      <div class="camera-rect">
        <label>距左墙 <input name="left" type="number" min="0" step="any"></label>
        <label>距黑板墙 <input name="front" type="number" min="0" step="any"></label>
        <label>宽度 <input name="width" type="number" min="0" step="any"></label>
        <label>进深 <input name="depth" type="number" min="0" step="any"></label>
      </div>
    </details>
    <label class="camera-choice" hidden>摄像头 <select><option value="">默认本机摄像头</option><option value="${ROBOT_CAMERA_ID}">Bumi 内置摄像头</option></select></label>
    <video autoplay playsinline muted hidden></video>
    <canvas hidden aria-label="在拍摄的地面照片上标记四角、双脚与朝向"></canvas>
    <p class="camera-note" role="status"></p>
    <div class="camera-actions">
      <button type="button" data-open>开启摄像头</button>
      <button type="button" data-snap hidden>拍照</button>
      <button type="button" data-undo hidden>撤销上一个点</button>
      <button type="button" data-use hidden>采用此位置</button>
      <button type="button" data-reset-floor hidden>重新标定地面</button>
      <button type="button" data-cancel>取消</button>
    </div>`;
  const find = <T extends Element>(selector: string) => dialog.querySelector<T>(selector)!;
  const video = find<HTMLVideoElement>("video"), canvas = find<HTMLCanvasElement>("canvas");
  const open = find<HTMLButtonElement>("[data-open]"), snap = find<HTMLButtonElement>("[data-snap]");
  const undo = find<HTMLButtonElement>("[data-undo]"), use = find<HTMLButtonElement>("[data-use]");
  const note = find<HTMLElement>(".camera-note"), choice = find<HTMLElement>(".camera-choice");
  const select = find<HTMLSelectElement>("select");
  const resetFloor = find<HTMLButtonElement>("[data-reset-floor]");
  let reference = locate ? readReference(room) : undefined;
  // Automatic sync uses the fixed external floor reference, never a moving first-person view.
  let lastDeviceId = !locate && prefersRobotCamera() ? ROBOT_CAMERA_ID : reference?.deviceId;
  if (!locate) {
    select.value = lastDeviceId || "";
    choice.hidden = false;
  }
  let autoSync = Boolean(reference && !forceSetup);
  let reconfigured = false;
  function resetReference() {
    reference = undefined;
    autoSync = false;
    reconfigured = false;
  }
  if (forceSetup) resetReference();
  const region = { ...(reference?.region || { left: 0, front: 0, width: room.roomWidth, depth: room.roomDepth }) };
  for (const key of Object.keys(region) as (keyof ReferenceRect)[]) {
    const input = find<HTMLInputElement>(`[name="${key}"]`);
    input.value = String(region[key]);
    input.oninput = () => { region[key] = input.valueAsNumber; };
  }

  let active = true;
  let stream: MediaStream | undefined;
  let closeRobot: (() => void) | undefined;
  let robotFrame: HTMLCanvasElement | undefined;
  let generation = 0;
  let captureSize = { videoWidth: 0, videoHeight: 0 };
  let deadline: number | undefined;
  let finishSync: (pose: SyncPose) => void;
  const points: Point2D[] = [];
  const photo = document.createElement("canvas");

  function stopStream() {
    generation++;
    if (deadline !== undefined) { window.clearTimeout(deadline); deadline = undefined; }
    closeRobot?.();
    closeRobot = undefined;
    robotFrame = undefined;
    stream?.getTracks().forEach(track => track.stop());
    stream = undefined;
    video.srcObject = null;
    video.hidden = true;
    choice.hidden = true;
    snap.hidden = true;
  }

  function cameraError(message: string) {
    stopStream();
    canvas.hidden = true;
    choice.hidden = !!locate;
    note.textContent = message;
    open.disabled = open.hidden = false;
    open.textContent = "重新开启摄像头";
    resetFloor.hidden = !locate;
  }

  async function locatePhoto(corners: FloorQuad, rect: ReferenceRect) {
    if (!locate) return;
    const ticket = ++generation;
    use.hidden = undo.hidden = open.hidden = resetFloor.hidden = true;
    canvas.hidden = true;
    note.textContent = "正在识别小布米的位置和朝向，请让机器人保持静止…";
    deadline = window.setTimeout(() => cameraError("同步超时，请重试。"), 20000);
    try {
      const result = await locate(classroomJpeg(photo));
      if (!active || ticket !== generation) return;
      if (!result?.robot || !result.headingPoint) {
        throw new Error(result?.reason || "无法确认唯一小布米的双脚和朝向。请调整画面后重试。");
      }
      const pose = cameraFloorPose([...corners, result.robot, result.headingPoint], room, rect);
      if (!pose) throw new Error("无法定位小布米。");
      if (reconfigured && reference) {
        try { window.localStorage.setItem(referenceKey, JSON.stringify(reference)); } catch { /* This sync still uses the selected reference. */ }
      }
      finishSync(reconfigured ? { ...pose, reconfigured: true } : pose);
    } catch (cause) {
      if (active && ticket === generation) cameraError(`同步失败。${cause instanceof Error ? cause.message : String(cause)}`);
    }
  }

  async function showSources(ticket: number) {
    const devices = await navigator.mediaDevices?.enumerateDevices?.().catch(() => []) || [];
    if (!active || ticket !== generation) return;
    const cameras = devices.filter(d => d.kind === "videoinput" && d.deviceId);
    const options = cameras.map((d, index) => new Option(d.label || `摄像头 ${index + 1}`, d.deviceId));
    if (!locate) {
      options.unshift(new Option("默认本机摄像头", ""), new Option("Bumi 内置摄像头", ROBOT_CAMERA_ID));
    }
    select.replaceChildren(...options);
    select.value = lastDeviceId || "";
    choice.hidden = options.length < 2;
  }

  async function startRobot(ticket: number) {
    // Decode outside the visible canvas so an old frame cannot overwrite a
    // still photo or another source after cancellation.
    const buffer = document.createElement("canvas");
    let decoding = false;
    const current = () => active && ticket === generation;
    const waiting = () => { if (current()) cameraError("没有收到 Bumi 画面，请检查机器人 Wi-Fi 连接后重试。"); };
    deadline = window.setTimeout(waiting, 20000);
    note.textContent = "正在等待 Bumi 内置摄像头画面…";
    const close = await openRobotCamera((image, mime) => {
      if (!current() || decoding) return;
      decoding = true;
      void paintExternalFrame(buffer, image, mime, "Bumi 内置摄像头").then(() => {
        if (!current()) return;
        if (canvas.width !== buffer.width || canvas.height !== buffer.height) {
          canvas.width = buffer.width;
          canvas.height = buffer.height;
        }
        canvas.getContext("2d")!.drawImage(buffer, 0, 0);
        window.clearTimeout(deadline);
        deadline = window.setTimeout(waiting, 20000);
        if (!robotFrame) {
          robotFrame = canvas;
          canvas.hidden = snap.hidden = false;
          open.hidden = true;
          note.textContent = "正在使用 Bumi 内置摄像头。请确认双脚和参照区入镜后拍照。";
        }
      }).catch(() => {
        if (current()) cameraError("无法显示 Bumi 画面，请重新开启摄像头。");
      }).finally(() => { decoding = false; });
    }, reason => {
      if (current()) cameraError(reason || "Bumi 内置摄像头已断开。");
    }, message => {
      if (current() && !robotFrame) note.textContent = message;
    });
    if (!current()) close();
    else closeRobot = close;
  }

  async function startCamera(deviceId = lastDeviceId) {
    stopStream();
    const ticket = generation;
    points.length = 0;
    canvas.hidden = undo.hidden = use.hidden = true;
    open.disabled = true;
    resetFloor.hidden = true;
    choice.hidden = !!locate;
    lastDeviceId = deviceId;
    note.textContent = "正在打开摄像头…";
    try {
      if (!locate && deviceId === ROBOT_CAMERA_ID) {
        await startRobot(ticket);
        return;
      }
      deadline = window.setTimeout(() => cameraError("打开摄像头超时。请检查相机权限并重试。"), 20000);
      if (!navigator.mediaDevices?.getUserMedia) throw new Error("当前窗口无法使用摄像头。");
      const next = await navigator.mediaDevices.getUserMedia({ audio: false,
        video: deviceId ? { deviceId: { exact: deviceId } } : { facingMode: { ideal: "environment" } } });
      if (!active || ticket !== generation) { next.getTracks().forEach(t => t.stop()); return; }
      stream = next;
      const track = next.getVideoTracks()[0];
      if (!track || track.readyState === "ended") throw new Error("没有收到摄像头画面。");
      track.onended = () => { if (active && ticket === generation) cameraError("摄像头已断开。"); };
      video.muted = true;
      video.hidden = false;
      video.srcObject = next;
      await video.play();
      // Some touch-panel WebViews resolve play() before the first decoded
      // frame has dimensions. Keep the acquisition timeout and the saved map.
      while (active && ticket === generation &&
             (!video.videoWidth || !video.videoHeight || video.readyState < 2)) {
        await new Promise(resolve => window.setTimeout(resolve, 32));
      }
      if (!active || ticket !== generation) return;
      if (deadline !== undefined) { window.clearTimeout(deadline); deadline = undefined; }
      lastDeviceId = track.getSettings?.().deviceId || deviceId;
      if (autoSync && reference) {
        if (lastDeviceId === reference.deviceId && video.videoWidth === reference.videoWidth &&
            video.videoHeight === reference.videoHeight && video.readyState >= 2) {
          takePhoto();
          return;
        }
        autoSync = false;
      }
      snap.hidden = false;
      open.hidden = true;
      note.textContent = reference && locate ? "当前画面尺寸或摄像头已改变，请拍照重新标定地面。" : "确认机器人和参照区入镜后拍照。";
      await showSources(ticket);
    } catch (cause) {
      if (active && ticket === generation) {
        if (deviceId === ROBOT_CAMERA_ID) {
          cameraError(`无法开启 Bumi 内置摄像头，请检查机器人 Wi-Fi 连接。${cause instanceof Error ? cause.message : String(cause)}`);
          return;
        }
        if (locate) lastDeviceId = undefined;
        cameraError("无法打开摄像头，请检查连接和相机权限。" +
          (cause instanceof Error ? " " + cause.message : ""));
      }
    }
  }

  function markPrompt() {
    const finished = points.length === (locate ? 4 : marks.length);
    undo.hidden = points.length === 0;
    use.hidden = !finished;
    note.textContent = finished ? (locate ? "确认四角后，将使用本次照片识别小布米。" : "核对脚下位置和朝向，确认后将它们带回虚拟教室。") :
      `${points.length + 1} / ${locate ? 4 : 6}　点击${points.length < 4 ? "参照区的" : ""}${marks[points.length]}。（面向黑板区分前后左右）`;
  }
  open.onclick = () => { void startCamera(); };
  resetFloor.onclick = () => { resetReference(); void startCamera(); };
  select.onchange = () => {
    autoSync = false;
    lastDeviceId = select.value;
    if (stream || robotFrame || open.disabled) void startCamera(lastDeviceId);
    else note.textContent = "请点击开启摄像头。";
  };
  function takePhoto() {
    if (!robotFrame && (!stream || !video.videoWidth || !video.videoHeight || video.readyState < 2)) {
      note.textContent = "摄像头尚未传来画面，请稍后再拍。";
      return;
    }
    // Scale uniformly before drawing. The preview and clicks then share exactly these pixels.
    const videoWidth = robotFrame?.width ?? video.videoWidth;
    const videoHeight = robotFrame?.height ?? video.videoHeight;
    const scale = Math.min(1, 1600 / Math.max(videoWidth, videoHeight));
    captureSize = { videoWidth, videoHeight };
    photo.width = Math.max(1, Math.round(videoWidth * scale));
    photo.height = Math.max(1, Math.round(videoHeight * scale));
    try {
      photo.getContext("2d")!.drawImage(robotFrame || video, 0, 0, photo.width, photo.height);
      canvas.width = photo.width;
      canvas.height = photo.height;
      paintPhoto(canvas, photo, points);
    } catch {
      cameraError("拍照失败，请重新开启摄像头。");
      return;
    }
    stopStream();
    if (locate && autoSync && reference) {
      void locatePhoto(reference.corners, reference.region);
      return;
    }
    open.disabled = open.hidden = canvas.hidden = false;
    open.textContent = "重新拍照";
    markPrompt();
  }
  snap.onclick = takePhoto;
  canvas.onclick = event => {
    if (robotFrame || points.length >= (locate ? 4 : marks.length)) return;
    const rect = canvas.getBoundingClientRect();
    const point = { x: (event.clientX - rect.left) / rect.width, y: (event.clientY - rect.top) / rect.height };
    try {
      cameraFloorPose([...points, point], room, region);
      points.push(point);
      paintPhoto(canvas, photo, points);
      markPrompt();
    } catch (cause) { note.textContent = (cause as Error).message; }
  };
  undo.onclick = () => {
    points.pop();
    paintPhoto(canvas, photo, points);
    markPrompt();
  };

  return new Promise(resolve => {
    const previousFocus = document.activeElement;
    function finish(pose: SyncPose | null) {
      if (!active) return;
      active = false;
      signal.removeEventListener("abort", cancel);
      stopStream();
      dialog.remove();
      photo.width = canvas.width = 0;
      if (previousFocus instanceof HTMLElement && previousFocus.isConnected) previousFocus.focus();
      resolve(pose);
    }
    const cancel = () => finish(null);
    finishSync = finish;
    if (locate) use.textContent = "建立参照并同步";
    use.onclick = () => {
      try {
        if (locate) {
          cameraFloorPose(points, room, region);
          if (points.length !== 4) return;
          const corners = [...points] as FloorQuad;
          reconfigured = true;
          reference = undefined;
          if (lastDeviceId) {
            reference = { ...room, ...captureSize, deviceId: lastDeviceId, corners, region: { ...region } };
            autoSync = true;
          }
          void locatePhoto(corners, { ...region });
          return;
        }
        const pose = cameraFloorPose(points, room, region);
        if (pose) finish(pose);
      } catch (cause) { note.textContent = (cause as Error).message; }
    };
    find<HTMLButtonElement>("[data-cancel]").onclick = cancel;
    dialog.oncancel = event => { event.preventDefault(); cancel(); };
    dialog.onkeydown = event => { if (event.key === "Escape") { event.preventDefault(); cancel(); } };
    dialog.onclose = cancel;
    signal.addEventListener("abort", cancel, { once: true });
    document.body.appendChild(dialog);
    if (typeof dialog.showModal === "function") dialog.showModal();
    else dialog.setAttribute("open", "");
    open.focus();
    if (locate) void startCamera();
  });
}
