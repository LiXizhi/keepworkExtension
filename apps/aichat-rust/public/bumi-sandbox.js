// The classroom owns the renderer, cameras, robot and input. This scene owns
// only its ground, light, objects and editing gestures for this window.
window.createBumiSandbox = function ({
  T, canvas, container, addBox, addSph, makeChild, robot, clearance, raycaster,
  aimRay, ground, setDragging, allowDrag, stopInput,
}) {
  const scene = new T.Scene();
  scene.name = 'sandbox';
  scene.background = new T.Color(0xe4eff7);
  const start = { x: 0, z: 2.5, yaw: Math.PI };
  const bounds = { left: -8, right: 8, front: -8, rear: 8 };
  const floor = addBox(scene, 0xc2cbd1, 0, -0.06, 0, 16, 0.12, 16, false);
  floor.name = 'sandbox-floor';
  const grid = new T.GridHelper(16, 32, 0xb9c8d2, 0xb9c8d2);
  const major = new T.GridHelper(16, 16, 0x9dafba, 0x9dafba);
  for (const layer of [grid, major]) {
    layer.material.transparent = true;
    layer.material.opacity = layer === major ? 0.46 : 0.4;
    layer.material.depthWrite = false;
    layer.position.y = 0.002;
    scene.add(layer);
  }
  scene.add(new T.HemisphereLight(0xffffff, 0xbecdd8, 0.76));
  const sun = new T.DirectionalLight(0xfffbef, 0.58);
  sun.position.set(-6, 13, 5);
  sun.castShadow = true;
  sun.shadow.mapSize.set(2048, 2048);
  Object.assign(sun.shadow.camera, { left: -12, right: 12, top: 12, bottom: -12, far: 32 });
  sun.shadow.camera.updateProjectionMatrix();
  scene.add(sun);

  const types = [
    ['red', '🔴', '红球', 0xeb3540], ['green', '🟢', '绿球', 0x10b866],
    ['blue', '🔵', '蓝球', 0x2674f2], ['yellow', '🟡', '黄球', 0xffce00],
    ['duck', '🐤', '小黄鸭', 0xffce19], ['boy', '👦', '小男孩', 0x249be6],
    ['girl', '👧', '小女孩', 0xf06b91],
  ];
  const items = new T.Group();
  items.name = 'sandbox-items';
  scene.add(items);
  const ring = new T.Mesh(new T.RingGeometry(0.90, 1, 48),
    new T.MeshBasicMaterial({ color: 0x008569, side: T.DoubleSide }));
  ring.rotation.x = -Math.PI / 2;
  ring.visible = false;
  scene.add(ring);
  const tray = document.createElement('div');
  tray.hidden = true;
  tray.className = 'sandbox-tray';
  tray.innerHTML = `<div class="sandbox-palette" role="group" aria-label="点击添加或拖到地面"></div>
    <button type="button" data-remove disabled>删除</button>
    <button type="button" data-clear>清空物品</button>`;
  container.querySelector('#bumi-twin-status').before(tray);
  const palette = tray.querySelector('.sandbox-palette');
  const remove = tray.querySelector('[data-remove]');
  const clear = tray.querySelector('[data-clear]');
  const notice = document.createElement('div');
  notice.className = 'sandbox-notice';
  notice.setAttribute('role', 'status');
  canvas.parentElement.append(notice);
  let noticeTimer;
  function tell(text) {
    clearTimeout(noticeTimer);
    notice.textContent = text;
    if (text) noticeTimer = setTimeout(() => { notice.textContent = ''; }, 1800);
  }

  let serial = 0;
  function create(key) {
    const [, , name, color] = types.find(t => t[0] === key);
    const item = new T.Group();
    const child = key === 'boy' || key === 'girl';
    const kind = child ? 'child' : key === 'duck' ? 'duck' : 'ball';
    const radius = child ? 0.29 : key === 'duck' ? 0.32 : 0.17;
    item.name = 'sandbox-' + key + '-' + (++serial);
    // Position and yaw are the group's live transform, in metres and radians.
    item.userData = { id: item.name, kind, key, name, color, radius };
    if (child) makeChild(item, color, key === 'girl');
    else if (kind === 'ball') addSph(item, color, 0, radius, 0, radius, radius, radius);
    else {
      addSph(item, color, 0, 0.15, 0, 0.195, 0.15, 0.248);
      addSph(item, color, 0, 0.336, 0.095, 0.143, 0.149, 0.14);
      addSph(item, 0xff8315, 0, 0.316, 0.235, 0.089, 0.035, 0.082);
      addSph(item, color, 0, 0.21, -0.20, 0.078, 0.065, 0.114).rotation.x = 0.55;
      for (const side of [-1, 1]) {
        addSph(item, 0xffb40e, side * 0.16, 0.17, -0.027, 0.054, 0.085, 0.136);
        addSph(item, 0x1a2333, side * 0.077, 0.376, 0.208, 0.018, 0.022, 0.018);
        addSph(item, 0xffffff, side * 0.077, 0.383, 0.222, 0.006, 0.006, 0.006);
      }
      item.rotation.y = -0.43;
    }
    const size = new T.Box3().setFromObject(item).getSize(new T.Vector3());
    item.userData.size = size.toArray();
    return item;
  }
  function blocked(x, z, radius = clearance, ignore) {
    if (Math.max(Math.abs(x), Math.abs(z)) + radius > 8) return 'wall';
    return items.children.some(o => o !== ignore &&
      Math.hypot(x - o.position.x, z - o.position.z) < radius + o.userData.radius) ? 'furniture' : '';
  }
  function valid(item, x, z) {
    const r = item.userData.radius + 0.025;
    return !blocked(x, z, r, item) && [start, robot()].every(p => Math.hypot(x - p.x, z - p.z) >= r + clearance);
  }
  function place(item, x, z) {
    item.position.set(x, 0, z);
    if (item.parent !== items) items.add(item);
  }
  for (const [key, x, z] of [['red', -0.74, 0.15], ['blue', 0.8, -0.4], ['green', -0.4, -1.65], ['duck', 0.12, 0.7]]) {
    place(create(key), x, z);
  }

  let selected = null;
  let drag = null;
  function highlight(item, ok = true) {
    ring.visible = !!item;
    if (!item) return;
    ring.position.set(item.position.x, 0.012, item.position.z);
    ring.scale.setScalar(item.userData.radius + 0.065);
    ring.material.color.setHex(ok ? 0x008569 : 0xe63237);
  }
  function select(item) {
    selected = item;
    remove.disabled = !item;
    clear.disabled = !items.children.length;
    highlight(item);
  }
  function addNearRobot(key) {
    const item = create(key);
    const { x, z, yaw } = robot();
    for (const distance of [2, 2.8, 3.6, 1.2, 4.4]) {
      for (let i = 0; i < 32; i++) {
        const angle = yaw + Math.ceil(i / 2) * (i % 2 ? -1 : 1) * Math.PI / 16;
        const px = x + Math.sin(angle) * distance, pz = z + Math.cos(angle) * distance;
        if (!valid(item, px, pz)) continue;
        place(item, px, pz);
        select(item);
        return;
      }
    }
    tell('附近没有空位，请拖到其他空地');
  }

  const hit = new T.Vector3();
  function point(e) {
    const r = canvas.getBoundingClientRect();
    if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom ||
        document.elementFromPoint(e.clientX, e.clientY) !== canvas) return null;
    aimRay(e);
    return raycaster.ray.intersectPlane(ground, hit);
  }
  function begin(e, item, key) {
    if (drag || !allowDrag() || !e.isPrimary || e.button !== 0) return;
    const origin = item && point(e);
    if (item && !origin) return;
    stopInput();
    select(item);
    drag = { id: e.pointerId, owner: e.currentTarget, item, key, sx: e.clientX, sy: e.clientY,
      dx: origin ? item.position.x - origin.x : 0, dz: origin ? item.position.z - origin.z : 0 };
    setDragging(true);
    drag.owner.setPointerCapture(drag.id);
    e.preventDefault();
    e.stopImmediatePropagation();
  }
  function move(e) {
    if (!drag || e.pointerId !== drag.id) return;
    if (!drag.preview && Math.hypot(e.clientX - drag.sx, e.clientY - drag.sy) <= 5) return;
    if (!drag.preview) {
      drag.preview = drag.item ? drag.item.clone() : create(drag.key);
      scene.add(drag.preview);
      if (drag.item) drag.item.visible = false;
    }
    const p = point(e);
    const preview = drag.preview;
    preview.visible = !!p;
    drag.ok = false;
    if (!p) { highlight(null); return; }
    const x = p.x + drag.dx, z = p.z + drag.dz;
    preview.position.set(x, 0, z);
    drag.ok = valid(drag.item || preview, x, z);
    highlight(preview, drag.ok);
  }
  function finish(commit = false) {
    if (!drag) return;
    const { owner, id, item, preview, key, ok } = drag;
    drag = null;
    if (owner.hasPointerCapture(id)) owner.releasePointerCapture(id);
    setDragging(false);
    if (item) item.visible = true;
    if (preview) scene.remove(preview);
    if (commit && preview && ok) {
      place(item || preview, preview.position.x, preview.position.z);
      select(item || preview);
    } else if (commit && !preview && key) addNearRobot(key);
    else {
      select(item);
      if (commit && preview) tell('请放在空地，避开物品、机器人和起点');
    }
  }
  function listen(el) {
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', e => {
      if (e.pointerId !== drag?.id) return;
      move(e);
      finish(true);
      e.stopImmediatePropagation();
    }, true);
    for (const type of ['pointercancel', 'lostpointercapture']) {
      el.addEventListener(type, e => { if (drag?.id === e.pointerId) finish(); });
    }
  }
  listen(canvas);
  for (const [key, icon, name] of types) {
    const button = document.createElement('button');
    button.type = 'button';
    button.dataset.item = key;
    button.setAttribute('aria-label', name);
    const label = document.createElement('span');
    label.textContent = ' ' + name;
    button.append(icon, label);
    button.title = '点击添加或拖到地面 · ' + name;
    button.addEventListener('pointerdown', e => begin(e, null, key));
    button.addEventListener('click', e => { if (!e.detail && !drag) addNearRobot(key); });
    listen(button);
    palette.append(button);
  }
  remove.addEventListener('click', () => {
    finish();
    if (selected) items.remove(selected);
    select(null);
  });
  clear.addEventListener('click', () => {
    finish();
    items.clear();
    select(null);
  });
  return {
    scene, start, bounds, floor, blocked,
    get dragging() { return !!drag; },
    setActive(active) {
      finish();
      select(null);
      tell('');
      tray.hidden = !active;
    },
    cancel() { finish(); },
    pick(e, bumi) {
      if (drag) return true;
      scene.updateMatrixWorld(true);
      aimRay(e);
      for (const { object } of raycaster.intersectObjects([items, bumi], true)) {
        if (!object.isMesh || object.material.transparent) continue;
        let node = object;
        while (node && node.visible && node.parent !== items && node !== bumi) node = node.parent;
        if (!node?.visible) continue;
        if (node === bumi) break;
        begin(e, node);
        return true;
      }
      select(null);
      return false;
    },
    key(key) {
      if (key === 'Escape' && (drag || selected)) {
        if (drag) finish();
        else select(null);
        return true;
      }
      if (key === 'Delete' && selected && !drag) { remove.click(); return true; }
      return false;
    },
    dispose() {
      finish();
      clearTimeout(noticeTimer);
      for (const mesh of [grid, major, ring]) { mesh.geometry.dispose(); mesh.material.dispose(); }
      sun.shadow.dispose();
      tray.remove();
      notice.remove();
    }
  };
};
