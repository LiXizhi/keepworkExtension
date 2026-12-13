(async () => {
  // The sandbox handles its own events. RC003 Menu arrives separately via postMessage.
  document.addEventListener("contextmenu", event => event.preventDefault(), true);

  const mount = document.getElementById("simulator-mount");
  const greeting = document.getElementById("bumi-greeting");
  const notify = (state, data = {}) => parent.postMessage({ bumiSimulator: state, ...data }, "*");
  const classroomMenuColumns = 2;
  const arrowOffsets = new Map([
    ["ArrowUp", [-1, 0]], ["ArrowDown", [1, 0]],
    ["ArrowLeft", [0, -1]], ["ArrowRight", [0, 1]],
  ]);
  let remote = false;
  let remoteMenu = false;
  let menuRevision = 0;
  let screenshotRevision = 0;
  let displayedScreenshot = 0;
  const missing = [];
  // Check a course style that actually applied. A failed stylesheet can still have a sheet object.
  if (!getComputedStyle(document.documentElement).getPropertyValue("--brand").trim()) missing.push("bumi-course.css");
  if (!window.THREE) missing.push("bumi-three-r128.min.js");
  else if (!window.THREE.OrbitControls) missing.push("bumi-orbit-controls-r128.js");
  if (typeof window.mountClassroomSimulator !== "function") missing.push("bumi-classroom-scene.js");
  if (typeof window.createBumiSandbox !== "function") missing.push("bumi-sandbox.js");
  if (missing.length) {
    console.error("Classroom assets failed to load:", missing.join(", "));
    notify("missing-assets");
    return;
  }
  // The sandbox has an opaque origin. Its desktop parent owns localStorage.
  const savedLayout = await new Promise(resolve => {
    function receiveLayout(event) {
      if (event.source !== parent || event.data?.bumiSimulator !== "layout-load") return;
      window.removeEventListener("message", receiveLayout);
      resolve(event.data.layout);
    }
    window.addEventListener("message", receiveLayout);
    notify("layout-request");
  });
  let simulator;
  let footsteps;
  const cloudLayoutReplies = new Map();
  function finishCloudSave(requestId, localSaved) {
    const pending = cloudLayoutReplies.get(requestId);
    if (!pending) return;
    window.clearTimeout(pending.timer);
    cloudLayoutReplies.delete(requestId);
    notify("cloud-layout-result", { requestId, ...pending.reply, localSaved });
  }
  try {
    simulator = window.mountClassroomSimulator(mount, "english", dismissRemoteMenu, playGreeting, {
      savedLayout,
      onLayoutChange: (layout, calibrationId, cloudRequestId) => notify("layout-save", {
        layout: JSON.stringify(layout), calibrationId, cloudRequestId,
      }),
      onEditingChange: active => notify("layout-editing", { active }),
      onCalibrationChange: (active, saved, syncId, error) => notify("calibration-active", {
        active, saved, syncId, error, baselineSaved: saved && Boolean(simulator?.layoutState.layout.twinBaseline),
      }),
      onCameraRequest: request => notify("camera-request", request),
      onCameraCancel: requestId => notify("camera-cancel", { requestId }),
      onFootstep: () => footsteps?.play(),
      onFootstepsStopped: () => footsteps?.stop(),
      onActionStop: () => {
        if (greeting.paused) return;
        greeting.pause();
        greeting.currentTime = 0;
      },
    });
    // The upstream 2D fallback only draws the scene. Movement is implemented
    // in the WebGL animation loop.
    if (mount.querySelector("canvas")?.getContext("2d") !== null) {
      simulator.dispose();
      notify("no-webgl");
      return;
    }
  } catch (error) {
    console.error("Classroom initialization failed:", error);
    notify("unavailable");
    return;
  }

  function playGreeting() {
    if (!greeting.paused) return;
    void greeting.play().catch(error => console.warn("Bumi greeting could not play", error));
  }

  footsteps = window.createBumiFootstepAudio?.();
  if (footsteps) {
    const resumeFootsteps = event => { if (event.isTrusted) void footsteps.resume(); };
    window.addEventListener("keydown", resumeFootsteps, true);
    window.addEventListener("pointerup", resumeFootsteps, true);
    void footsteps.resume();
  }

  const menu = mount.querySelector("#bumi-actions");
  const toggle = mount.querySelector("#bumi-actions-toggle");
  const actions = Array.from(menu.querySelectorAll("button"));
  const controller = mount.querySelector(".mi-remote");
  controller.addEventListener("pointerdown", event => {
    if (simulator.scene === "classroom" && event.isTrusted && event.button === 0 && event.target.closest("button")) notify("screenshot-request");
  });
  controller.addEventListener("click", event => {
    // Keyboard and assistive activations do not have a preceding pointer press.
    if (simulator.scene === "classroom" && event.isTrusted && event.detail === 0 && event.target.closest("button")) notify("screenshot-request");
  });

  function showScreenshot(jpeg) {
    const revision = ++screenshotRevision;
    const url = URL.createObjectURL(new Blob([jpeg], { type: "image/jpeg" }));
    const image = new Image();
    image.onload = () => {
      URL.revokeObjectURL(url);
      if (simulator && revision > displayedScreenshot) {
        simulator.setTelevisionImage(image);
        displayedScreenshot = revision;
      }
    };
    image.onerror = () => URL.revokeObjectURL(url);
    image.src = url;
  }

  function showRemoteMenu(selection) {
    notify("pet-menu", { selection, revision: ++menuRevision });
  }

  function dismissRemoteMenu() {
    if (!remoteMenu) return;
    remoteMenu = false;
    menu.classList.remove("presented-at-chat-pet");
    showRemoteMenu(null);
  }

  function navigateMenu(code) {
    const columns = menu.classList.contains("presented-at-chat-pet") ? 1 : classroomMenuColumns;
    const current = Math.max(0, actions.indexOf(document.activeElement));
    const [rowOffset, columnOffset] = arrowOffsets.get(code);
    const row = Math.floor(current / columns) + rowOffset;
    const column = current % columns + columnOffset;
    if (column < 0 || column >= columns) return;
    const next = actions[row * columns + column];
    if (!next) return;
    next.focus({ preventScroll: true });
    if (remoteMenu) showRemoteMenu(next.dataset.rcPose);
  }

  function key(code, pressed) {
    if (!menu.hidden) {
      if (pressed) navigateMenu(code);
      return;
    }
    mount.dispatchEvent(new KeyboardEvent(pressed ? "keydown" : "keyup", {
      bubbles: true, cancelable: true, code,
    }));
  }

  function applyRemoteState({ motion, menuIndex, action }) {
    if (action === "stop") simulator.stopAction();
    if (action && action !== "stop") {
      actions.find(button => button.dataset.rcPose === action)?.click();
    } else if (menuIndex === null) {
      if (!menu.hidden && (remoteMenu || motion || action === "stop")) toggle.click();
    } else if (actions[menuIndex]) {
      if (!remoteMenu) {
        if (!menu.hidden) toggle.click();
        remoteMenu = true;
        menu.classList.add("presented-at-chat-pet");
        toggle.click();
      }
      const selection = actions[menuIndex];
      selection.focus({ preventScroll: true });
      showRemoteMenu(selection.dataset.rcPose);
    }
    simulator.setRemoteMotion(motion);
  }

  window.addEventListener("message", event => {
    if (!simulator || event.source !== parent) return;
    const message = event.data;
    if (message?.bumiSimulator === "scene-change") {
      const { scene, requestId, reset } = message;
      if (!Number.isSafeInteger(requestId) || !["classroom", "sandbox"].includes(scene)) return;
      const ok = simulator.changeScene(scene, reset === true);
      if (ok) displayedScreenshot = ++screenshotRevision;
      notify("scene-state", { requestId, ok, scene: simulator.scene });
    } else if (message?.bumiSimulator === "twin-state") {
      simulator.setTwinState(message.state);
    } else if (message?.bumiSimulator === "program-motion") {
      simulator.stopInput();
      if (!menu.hidden) toggle.click();
      if (!simulator.editingLayout && !simulator.calibrating) simulator.setRemoteMotion(message.motion);
    } else if (message?.bumiSimulator === "screenshot" && simulator.scene === "classroom" && message.jpeg instanceof ArrayBuffer) {
      showScreenshot(message.jpeg);
    } else if (message?.bumiSimulator === "remote") {
      simulator.stopInput();
      if (!menu.hidden) toggle.click();
      remote = message.enabled === true;
    } else if (message?.bumiSimulator === "pet-menu-result") {
      if (remoteMenu && message.revision === menuRevision) {
        menu.classList.toggle("presented-at-chat-pet", message.presented === true);
      }
    } else if (message?.bumiSimulator === "layout-save-result") {
      simulator.setLayoutSaveResult(message.saved === true, message.calibrationId);
      finishCloudSave(message.cloudRequestId, message.saved === true);
    } else if (message?.bumiSimulator === "camera-result") {
      simulator.cameraResult(message);
    } else if (message?.bumiSimulator === "sync-start") {
      const room = simulator.beginSync(message.syncId);
      notify("sync-ready", { syncId: message.syncId, ...simulator.layoutState, room });
    } else if (message?.bumiSimulator === "sync-apply") {
      simulator.applySync(message.syncId, message.pose, message.twinBaseline);
    } else if (message?.bumiSimulator === "calibration-cancel") {
      simulator.cancelCalibration(message.syncId);
    } else if (simulator.editingLayout || simulator.calibrating || (message?.bumiSimulator === "cloud-layout-load" && simulator.scene !== "classroom")) {
      if (message?.bumiSimulator === "cloud-layout-load") {
        notify("cloud-layout-result", { requestId: message.requestId, ok: false, error: '请先完成当前布置或校准。' });
      }
      return;
    } else if (message?.bumiSimulator === "cloud-layout-load") {
      const requestId = message.requestId;
      const result = simulator.applyCloudLayout(message.layout, requestId);
      if (result.ok && Number.isSafeInteger(requestId) && requestId > 0 && !cloudLayoutReplies.has(requestId)) {
        const timer = window.setTimeout(() => finishCloudSave(requestId, false), 4000);
        cloudLayoutReplies.set(requestId, { reply: result, timer });
      } else {
        notify("cloud-layout-result", { requestId, ...result, ...(result.ok && { localSaved: false }) });
      }
    } else if (message?.bumiSimulator === "remote-state" && remote) {
      applyRemoteState(message);
    } else if (message?.bumiSimulator === "key" && remote && arrowOffsets.has(message.code)) {
      key(message.code, message.pressed === true);
    } else if (message?.bumiSimulator === "menu" && remote) {
      if (menu.hidden) {
        remoteMenu = true;
        menu.classList.add("presented-at-chat-pet");
      }
      toggle.click();
      if (remoteMenu) showRemoteMenu(actions[0].dataset.rcPose);
    } else if (message?.bumiSimulator === "ok" && remote) {
      if (menu.hidden) mount.querySelector('.mi-ok[data-rc-pose="wave"]')?.click();
      else if (actions.includes(document.activeElement)) document.activeElement.click();
    }
  });

  function handleKey(event) {
    if (!event.isTrusted) return;
    if (event.type === "keydown" && simulator.handleSandboxKey(event.key)) {
      event.preventDefault();
      event.stopImmediatePropagation();
      return;
    }
    const typing = event.target instanceof Element && event.target.closest("input,textarea,select,[contenteditable]");
    if (simulator.calibrating) {
      if (event.type === "keydown" && event.key === "Escape") {
        event.preventDefault();
        event.stopImmediatePropagation();
        simulator.cancelCalibration();
      }
      return;
    }
    if (simulator.editingLayout) {
      if (event.type === "keydown" && event.key === "Escape" && simulator.cancelLayoutInteraction()) {
        event.preventDefault();
        event.stopImmediatePropagation();
      }
      return;
    }
    if (simulator.scene === "classroom" && event.type === "keydown" && event.code === "KeyB" && !typing &&
        !event.repeat && !event.altKey && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      event.stopImmediatePropagation();
      notify("baseline-request");
      return;
    }
    if (remote && (arrowOffsets.has(event.code) || (event.key === "Enter" && !event.target.closest?.(".sandbox-tray button")))) {
      event.preventDefault();
      event.stopImmediatePropagation();
      return;
    }
    if (event.type === "keydown" && event.key === "Escape") {
      event.preventDefault();
      if (menu.hidden) notify("close");
      else toggle.click();
    } else if (event.type === "keydown" && !menu.hidden && arrowOffsets.has(event.code)) {
      event.preventDefault();
      navigateMenu(event.code);
    }
  }
  window.addEventListener("keydown", handleKey, true);
  window.addEventListener("keyup", handleKey, true);
  // WebKit can notify only the focused frame when the native window regains focus.
  window.addEventListener("focus", () => {
    void footsteps?.resume();
    notify("focus");
  });
  window.addEventListener("blur", () => simulator?.stopInput());
  document.addEventListener("visibilitychange", () => { if (document.hidden) simulator?.stopInput(); });
  window.addEventListener("pagehide", () => {
    greeting.pause();
    for (const { timer } of cloudLayoutReplies.values()) window.clearTimeout(timer);
    cloudLayoutReplies.clear();
    simulator.dispose();
    footsteps?.dispose();
    simulator = undefined;
  }, { once: true });
  notify("ready");
  notify("layout-state", simulator.layoutState);
})();
