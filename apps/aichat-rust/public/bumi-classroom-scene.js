// Adapted for desktop from Keepwork's bumi-classroom-lessons/classroom-sim.js (2026-11-29).
// 真实感 Three.js 3D 教室遥控仿真（含黑板、智慧大屏动态画面、课桌椅、含 SHY 学生的 3D 人物、持遥控器教师与双足行走小布米 + 2D 画布兜底）
(() => {
  'use strict';

  const deskSize = { halfX: 0.46, halfZ: 0.29 };
  const seatSize = { halfX: 0.23, halfZ: 0.175 };
  const desktopHeight = 0.65;
  const seatHeight = 0.39;
  const wallClearance = { side: 0.23, front: 0.36 };
  const geometryTolerance = 1e-8;
  const robotClearance = 0.16;
  const footContactHeight = 0.003;
  const bumiForwardSpeed = 0.5;
  const bumiBackwardSpeed = 0.32;
  const bumiSideSpeed = 0.36;
  // RC003 sends 80 of 127. Bumi SDK walking yaw scale is 1.0 rad/s at full input.
  const bumiTurnSpeed = 80 / 127;
  const dragTurnSpeed = 2 * Math.PI;
  const driveStartTime = 0.16;
  const driveStopTime = 0.10;
  const turnStartTime = 0.13;
  const turnStopTime = 0.09;
  const doublePressMs = 280;
  const turnHoldMs = 105;
  const twinStatusColors = {
    1: 0x14825a, 2: 0x1675bf, 3: 0x1675bf, 26: 0xe19816, 30: 0xd04848,
  };
  const directionKeys = {
    ArrowUp: 'up', KeyW: 'up', ArrowDown: 'down', KeyS: 'down',
    ArrowLeft: 'left', KeyA: 'left', ArrowRight: 'right', KeyD: 'right',
  };
  const isTurn = dir => dir === 'left' || dir === 'right';
  const turnSign = dir => dir === 'left' ? 1 : -1;
  const strideSpeed = dir => dir === 'up' ? bumiForwardSpeed : -bumiBackwardSpeed;
  const remoteMotionVectors = {
    forward: ['forward', bumiForwardSpeed], backward: ['forward', -bumiBackwardSpeed],
    turnLeft: ['turn', bumiTurnSpeed], turnRight: ['turn', -bumiTurnSpeed],
    strafeLeft: ['side', bumiSideSpeed], strafeRight: ['side', -bumiSideSpeed],
  };

  function rampSpeed(speed, target, dt, maxSpeed, rise, brake, commandTime = dt) {
    const slowing = speed !== 0 && (Math.sign(speed) !== Math.sign(target) || Math.abs(target) < Math.abs(speed));
    const rate = maxSpeed / (slowing ? brake : rise);
    const delta = target - speed;
    const timeToTarget = Math.abs(delta) / rate;
    const activeTime = target === 0 ? dt : commandTime;
    const rampTime = Math.min(activeTime, timeToTarget);
    const next = timeToTarget <= activeTime ? target : speed + Math.sign(delta) * rate * rampTime;
    const travel = (speed + next) * rampTime / 2 + target * (activeTime - rampTime);
    if (activeTime === dt) return { next, travel };
    const stopped = rampSpeed(next, 0, dt - activeTime, maxSpeed, rise, brake);
    return { next: stopped.next, travel: travel + stopped.travel };
  }
  const poseDurations = { dance: 3.8, wave: 2.4, handshake: 2.5, cheer: 2.1, tilt: 1.5 };
  const podiumBounds = { x: -2.35, z: -3.15, halfX: 0.57, halfZ: 0.35 };
  const teacherBounds = { x: 4.05, z: -2.05, halfX: 0.28, halfZ: 0.28 };
  const classroomStart = { x: 0, z: 2.15 };
  const mathStart = { x: -0.67, z: -1.58 };
  const mathGoal = { x: 0.67, z: -2.92 };
  const mathCones = [{ x: -0.22, z: -2.02 }, { x: 0.22, z: -2.48 }];
  const mathConeClearance = 0.25;
  const rowCountField = { key: 'rowCount', label: '行数', min: 1, max: 5, step: 1 };
  const columnCountField = { key: 'columnCount', label: '列数', min: 1, max: 8, step: 1 };
  const defaultColumnCount = 4;
  const defaultStudentCount = 8;
  const defaultSeatOffsetZ = 0.51;
  const rounded = value => Math.round(value * 1000) / 1000;
  const rowSpacingField = { key: 'rowSpacing', label: '行距', min: 1.35, max: 3.5, step: 0.001, value: 2.2 };
  const roomWidthField = { key: 'roomWidth', label: '教室宽度', min: 8, max: 16, value: 10.6, dragStep: 0.1 };
  const roomDepthField = { key: 'roomDepth', label: '教室进深', min: 7, max: 14, value: 8.6, dragStep: 0.1 };
  const roomEdges = {
    left: { field: roomWidthField, axis: 'x', direction: -1 },
    right: { field: roomWidthField, axis: 'x', direction: 1 },
    rear: { field: roomDepthField, axis: 'z', direction: 1 }
  };
  const spacingFields = [
    { key: 'columnSpacing', label: '同侧列距', min: 1.05, max: 2.3, value: 1.65 },
    { key: 'aisleWidth', label: '中央过道净宽', min: 1, max: 2.6, value: 1.78 }
  ];
  const studentCountField = { key: 'studentCount', label: '学生人数', min: 0,
    max: rowCountField.max * columnCountField.max, step: 1, value: defaultStudentCount };
  const roomFields = [roomWidthField, roomDepthField, rowSpacingField, ...spacingFields];
  const layoutFields = [roomWidthField, roomDepthField, ...spacingFields, studentCountField];
  const capacityFields = [rowCountField, columnCountField, studentCountField];

  function renderLayoutNumberField({ key, label, min, max, step = 0.01 }) {
    return `
      <div class="classroom-number-field">
        <label for="classroom-${key}">${label}</label>
        <div class="classroom-number-input">
          <input id="classroom-${key}" name="${key}" type="number" min="${min}" max="${max}" step="${step}"
            ${key === 'rowSpacing' ? 'placeholder="保留当前行距"' : 'required'}>
          <span class="classroom-number-grip" data-numeric-grip="${key}" title="上下拖动调整${label}" aria-hidden="true">↕</span>
        </div>
      </div>`;
  }

  function defaultLayout() {
    return {
      ...Object.fromEntries([rowSpacingField, ...layoutFields].map(({ key, value }) => [key, value])),
      rows: [{ x: 0, z: -0.95 }, { x: 0, z: 1.25 }],
      columns: Array.from({ length: defaultColumnCount }, () => ({ x: 0, z: 0 })),
      deskColor: '#dba670',
      deskDragMode: 'rows',
      seats: Array.from({ length: 2 }, () => Array.from({ length: defaultColumnCount }, defaultSeat))
    };
  }

  function defaultSeat() {
    return { kind: 'chair', color: '#c68b53', dx: 0, dz: defaultSeatOffsetZ };
  }

  function adjacentRowSpacings(rows) {
    return rows.slice(1).map((row, index) => rounded(row.z - rows[index].z));
  }

  function uniformRowSpacing(layout) {
    const gaps = adjacentRowSpacings(layout.rows);
    if (!gaps.length) return layout.rowSpacing;
    return gaps.every(gap => gap === gaps[0]) ? gaps[0] : null;
  }

  function furniturePositions(layout) {
    const innerX = (layout.aisleWidth + 2 * deskSize.halfX) / 2;
    const count = layout.columns.length;
    const leftCount = Math.floor(count / 2);
    return layout.rows.flatMap((row, rowIndex) => layout.columns.map((column, columnIndex) => {
      const { dx, dz, ...style } = layout.seats[rowIndex][columnIndex];
      let columnX = 0;
      if (count > 1) {
        columnX = columnIndex < leftCount
          ? -innerX - (leftCount - columnIndex - 1) * layout.columnSpacing
          : innerX + (columnIndex - leftCount) * layout.columnSpacing;
        if (count % 2) columnX -= layout.columnSpacing / 2;
      }
      const desk = { x: rounded(row.x + columnX + column.x), z: rounded(row.z + column.z), ...deskSize };
      return { rowIndex, columnIndex, desk,
        seat: { x: rounded(desk.x + dx), z: rounded(desk.z + dz), ...seatSize, ...style } };
    }));
  }

  function resizeSeating(layout, rowCount, columnCount, spacingInput) {
    const currentSpacing = uniformRowSpacing(layout);
    const spacing = Number.isFinite(spacingInput) ? spacingInput : layout.rowSpacing;
    const respace = Number.isFinite(spacingInput) && spacingInput !== currentSpacing;
    const firstZ = layout.rows[0].z;
    const lastZ = layout.rows[layout.rows.length - 1].z;
    const frontZ = rounded((firstZ + lastZ - (rowCount - 1) * spacing) / 2);
    const rows = Array.from({ length: rowCount }, (_, index) => ({
      x: layout.rows[index]?.x ?? 0,
      z: respace ? rounded(frontZ + index * spacing)
        : layout.rows[index]?.z ?? rounded(lastZ + (index - layout.rows.length + 1) * spacing)
    }));
    const columns = Array.from({ length: columnCount }, (_, index) => layout.columns[index] ?? { x: 0, z: 0 });
    const seats = rows.map((_, row) => columns.map((_, column) => layout.seats[row]?.[column] ?? defaultSeat()));
    return { ...layout, rows, columns, seats, rowSpacing: spacing };
  }

  function overlaps(a, b, margin = 0) {
    return Math.abs(a.x - b.x) < a.halfX + b.halfX + margin - geometryTolerance &&
      Math.abs(a.z - b.z) < a.halfZ + b.halfZ + margin - geometryTolerance;
  }

  function overlapsCircle(item, center, radius) {
    const dx = Math.max(0, Math.abs(center.x - item.x) - item.halfX);
    const dz = Math.max(0, Math.abs(center.z - item.z) - item.halfZ);
    return Math.hypot(dx, dz) < radius - geometryTolerance;
  }

  const pointAt = ({ x, z }) => ({ x, z, halfX: 0, halfZ: 0 });

  function robotObstacle(position, placements, room) {
    const robot = pointAt(position);
    if (!withinClassroom(robot, room, robotClearance)) return 'wall';
    const touches = item => overlaps(robot, item, robotClearance);
    return touches(room.podium) || touches(room.teacher) ||
      placements.some(({ desk, seat }) => touches(desk) || touches(seat)) ? 'furniture' : '';
  }

  function validPose(pose) {
    return pose && [pose.x, pose.z, pose.yaw].every(Number.isFinite) && Math.abs(pose.yaw) <= Math.PI;
  }

  function classroomGeometry({ roomWidth, roomDepth, podium }) {
    const halfWidth = roomWidth / 2;
    const halfDepth = roomDepth / 2;
    const depthChange = halfDepth - roomDepthField.value / 2;
    return {
      halfWidth, halfDepth,
      viewScale: Math.max(roomWidth / roomWidthField.value, roomDepth / roomDepthField.value),
      bounds: {
        left: -halfWidth + wallClearance.side, right: halfWidth - wallClearance.side,
        front: -halfDepth + wallClearance.front, rear: halfDepth
      },
      podium: { ...podiumBounds, x: podium?.x ?? podiumBounds.x, z: podium?.z ?? podiumBounds.z - depthChange },
      teacher: { ...teacherBounds, x: halfWidth - 1.25, z: teacherBounds.z - Math.max(0, depthChange) }
    };
  }

  function withinClassroom(item, { bounds }, margin = 0) {
    return item.x - item.halfX - margin >= bounds.left - geometryTolerance &&
      item.x + item.halfX + margin <= bounds.right + geometryTolerance &&
      item.z - item.halfZ - margin >= bounds.front - geometryTolerance &&
      item.z + item.halfZ + margin <= bounds.rear + geometryTolerance;
  }

  function placementError(item, obstacles, room, robot) {
    if (!Number.isFinite(item.x) || !Number.isFinite(item.z) ||
        !withinClassroom(item, room)) {
      return '家具超出教室可摆放范围。请检查教室尺寸和桌椅间距。';
    }
    if (obstacles.some(other => other !== item && overlaps(item, other))) {
      return '家具与课桌或座位重叠。';
    }
    if (overlaps(item, room.teacher)) return '请避开老师。';
    if ([classroomStart, robot].some(location => overlaps(item, pointAt(location), robotClearance))) {
      return '请为小布米和教室起点留出空间。';
    }
    if (item !== room.podium &&
        ([mathStart, mathGoal].some(location => overlaps(item, pointAt(location), robotClearance)) ||
         mathCones.some(cone => overlapsCircle(item, cone, mathConeClearance)))) {
      return '请为数学课起点、终点和道具留出空间。';
    }
    return '';
  }

  function layoutError(layout, placements, room, robot) {
    if (layout.initialPose && robotObstacle(layout.initialPose, placements, room)) {
      return '请为已校准的起点留出空间，或先重新校准起点。';
    }
    if (adjacentRowSpacings(layout.rows).some(gap => gap < rowSpacingField.min || gap > rowSpacingField.max)) {
      return `相邻两行的行距需为 ${rowSpacingField.min}–${rowSpacingField.max}。`;
    }
    const robotPoint = pointAt(robot);
    if (!withinClassroom(robotPoint, room, robotClearance) ||
        [room.podium, room.teacher].some(item => overlaps(robotPoint, item, robotClearance))) {
      return '请先将小布米移到调整后的教室空地。';
    }
    const obstacles = placements.flatMap(({ desk, seat }) => [desk, seat]);
    for (const item of [room.podium, ...obstacles]) {
      const error = placementError(item, obstacles, room, robot);
      if (error) return error;
    }
    return '';
  }

  function restoreLayout(savedLayout) {
    if (typeof savedLayout !== 'string') return;
    let layout;
    try {
      layout = JSON.parse(savedLayout);
    } catch {
      return;
    }
    if (!layout || typeof layout !== 'object') return;
    const { rows, columns, seats, studentCount, deskColor, deskDragMode, podium } = layout;
    const validPosition = point => point && Number.isFinite(point.x) && Number.isFinite(point.z);
    const validPositions = (positions, { min, max }) => Array.isArray(positions) &&
      positions.length >= min && positions.length <= max && positions.every(validPosition);
    const validColor = color => typeof color === 'string' && /^#[0-9a-f]{6}$/i.test(color);
    const validSeat = seat => seat && (seat.kind === 'chair' || seat.kind === 'stool') &&
      validColor(seat.color) && Number.isFinite(seat.dx) && Number.isFinite(seat.dz);
    if ((podium !== undefined && !validPosition(podium)) ||
        !validPositions(rows, rowCountField) || !validPositions(columns, columnCountField) ||
        !Array.isArray(seats) || seats.length !== rows.length ||
        !seats.every(row => Array.isArray(row) && row.length === columns.length && row.every(validSeat)) ||
        !Number.isInteger(studentCount) || studentCount < 0 || studentCount > rows.length * columns.length ||
        !validColor(deskColor) || (deskDragMode !== 'rows' && deskDragMode !== 'columns') ||
        !roomFields.every(({ key, min, max }) => Number.isFinite(layout[key]) && layout[key] >= min && layout[key] <= max)) {
      return;
    }
    const placements = furniturePositions(layout), room = classroomGeometry(layout);
    if (!validPose(layout.initialPose) || robotObstacle(layout.initialPose, placements, room)) delete layout.initialPose;
    if (!validPose(layout.twinBaseline?.physical) || !validPose(layout.twinBaseline?.virtual) ||
        typeof layout.twinBaseline.reference !== 'string') delete layout.twinBaseline;
    if (!layoutError(layout, placements, room, classroomStart)) return layout;
  }

  function fitSeating(next, robot) {
    const items = furniturePositions(next).flatMap(({ desk, seat }) => [desk, seat]);
    const extentX = Math.max(...items.map(item => Math.abs(item.x) + item.halfX));
    const front = Math.min(...items.map(item => item.z - item.halfZ));
    const rear = Math.max(...items.map(item => item.z + item.halfZ));
    // Round outward to the panel's dimension step and keep the existing room if it fits.
    const requiredSize = halfExtent => Math.ceil(2 * halfExtent * 100 - geometryTolerance) / 100;
    const roomWidth = Math.max(next.roomWidth, requiredSize(extentX + wallClearance.side));
    const maxHalfDepth = roomDepthField.max / 2;
    const minShift = rounded(-maxHalfDepth + wallClearance.front - front);
    const maxShift = rounded(maxHalfDepth - rear);
    if (roomWidth > roomWidthField.max || minShift > maxShift) return null;

    // Translate rows together to retain row gaps and custom seat offsets. Try the
    // position closest to the requested grid first, then look for clearance around it.
    const preferredShift = Math.max(minShift, Math.min(0, maxShift));
    const shiftStep = 0.1;
    const maxSteps = Math.ceil((maxShift - minShift) / shiftStep);
    for (let step = 0; step <= maxSteps; step++) {
      const distance = step * shiftStep;
      const shifts = step === 0 ? [preferredShift] : [preferredShift - distance, preferredShift + distance];
      for (const shift of shifts.map(rounded)) {
        if (shift < minShift || shift > maxShift) continue;
        const requiredDepth = requiredSize(Math.max(wallClearance.front - front - shift, rear + shift));
        const rows = next.rows.map(row => ({ ...row, z: rounded(row.z + shift) }));
        const candidate = { ...next, roomWidth, roomDepth: Math.max(next.roomDepth, requiredDepth), rows };
        const placements = furniturePositions(candidate);
        if (!layoutError(candidate, placements, classroomGeometry(candidate), robot)) return candidate;
        // A deeper room also moves the teacher and the default podium towards the front wall.
        if (candidate.roomDepth < roomDepthField.max) {
          candidate.roomDepth = roomDepthField.max;
          if (!layoutError(candidate, placements, classroomGeometry(candidate), robot)) return candidate;
        }
      }
    }
    return null;
  }

  function drawTelevision(ctx, x, y, width, height, image) {
    ctx.fillStyle = '#0f172a';
    ctx.fillRect(x, y, width, height);
    if (image) {
      const scale = Math.min(width / image.naturalWidth, height / image.naturalHeight);
      const w = image.naturalWidth * scale;
      const h = image.naturalHeight * scale;
      ctx.drawImage(image, x + (width - w) / 2, y + (height - h) / 2, w, h);
    } else {
      ctx.fillStyle = '#e2e8f0';
      ctx.font = `${Math.round(height / 12)}px sans-serif`;
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText('按遥控器显示桌面', x + width / 2, y + height / 2);
    }
  }

  // Fallback 2D visual classroom if WebGL / Three.js cannot initialize
  function mount2DFallback(stageEl, state) {
    const canvas = document.createElement('canvas');
    canvas.width = 960;
    canvas.height = 540;
    canvas.className = 'sim-canvas';
    stageEl.appendChild(canvas);
    const ctx = canvas.getContext('2d');
    let televisionImage;
    let raf = 0;
    let paused = false;
    function frame() {
      if (paused) return;
      ctx.fillStyle = '#d9b88c';
      ctx.fillRect(0, 0, 960, 540);
      ctx.strokeStyle = 'rgba(120,78,38,0.18)';
      for (let x = 0; x < 960; x += 48) {
        ctx.beginPath(); ctx.moveTo(x, 90); ctx.lineTo(x, 540); ctx.stroke();
      }
      ctx.fillStyle = '#ece6d8';
      ctx.fillRect(0, 0, 960, 96);
      ctx.fillStyle = '#24523b';
      ctx.fillRect(140, 12, 680, 74);
      drawTelevision(ctx, 350, 14, 260, 70, televisionImage);
      const cols = [190, 350, 610, 770], rows = [230, 390];
      rows.forEach((ry, ri) => cols.forEach((cx, ci) => {
        ctx.fillStyle = '#b77946';
        ctx.fillRect(cx - 52, ry - 26, 104, 52);
        const isShy = ri === 1 && ci === 1;
        ctx.fillStyle = isShy ? '#8b5cf6' : '#3b82f6';
        ctx.beginPath(); ctx.arc(cx, ry + 36, 18, 0, Math.PI * 2); ctx.fill();
        ctx.fillStyle = '#292524';
        ctx.beginPath(); ctx.arc(cx, ry + 34, 15, 0, Math.PI * 2); ctx.fill();
      }));
      ctx.fillStyle = '#b47b48';
      ctx.beginPath(); ctx.arc(900, 210, 22, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = '#111827';
      ctx.fillRect(872, 205, 16, 8);
      const bx = 480 + state.rx * 95, by = 290 + state.rz * 75;
      ctx.save();
      ctx.translate(bx, by);
      ctx.rotate(-state.ry);
      ctx.fillStyle = '#ffffff';
      ctx.beginPath(); ctx.arc(0, 0, 20, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = '#0f172a';
      ctx.fillRect(-11, -14, 22, 7);
      ctx.restore();
      raf = requestAnimationFrame(frame);
    }
    raf = requestAnimationFrame(frame);
    return {
      setTelevisionImage(image) {
        televisionImage = image;
      },
      pause() {
        paused = true;
        cancelAnimationFrame(raf);
      },
      resume() {
        if (!paused) return;
        paused = false;
        raf = requestAnimationFrame(frame);
      },
      dispose() {
        paused = true;
        cancelAnimationFrame(raf);
      }
    };
  }

  window.mountClassroomSimulator = function mountClassroomSimulator(
    container, initialMode = 'english', onActionsClosed, onWave,
    { savedLayout, onLayoutChange, onEditingChange, onFootstep, onFootstepsStopped,
      onCalibrationChange, onCameraRequest, onCameraCancel, onActionStop } = {}
  ) {
    const state = {
      mode: initialMode,
      rx: classroomStart.x,
      rz: classroomStart.z,
      ry: Math.PI, // facing -Z (toward smartboard & students)
      targetX: null,
      targetZ: null,
      pose: '',
      poseTime: 0,
      resetMotion: true,
      remoteFlash: 0
    };

    container.innerHTML = `
      <div class="sim3d-wrap">
        <div class="sim3d-topbar">
          <div class="sim3d-cams" role="group" aria-label="切换观察视角">
            <button type="button" data-sim-cam="overview" aria-pressed="true">🎥 全景视角</button>
            <button type="button" data-sim-cam="follow" aria-pressed="false">🤖 跟拍小布米</button>
            <button type="button" data-sim-cam="first-person" aria-pressed="false" title="从小布米眼睛的位置向前看">👁️ 主视角</button>
          </div>
          <div class="sim3d-tools">
            <button type="button" id="classroom-calibrate" aria-expanded="false" aria-controls="classroom-calibration" disabled>手动校准</button>
            <button type="button" id="classroom-layout-toggle" aria-pressed="false" aria-controls="classroom-layout" disabled>布置教室</button>
          </div>
        </div>
        <div class="sim3d-workspace">
          <div class="sim3d-stage" id="sim3d-stage" aria-label="3D 教室互动仿真画面">
            <div id="classroom-resize-handles" class="classroom-resize-handles" role="group" aria-label="调整教室尺寸" hidden>
              <button type="button" data-room-edge="left" aria-label="拖动左边缘调整宽度" title="拖动调整宽度">↔</button>
              <button type="button" data-room-edge="right" aria-label="拖动右边缘调整宽度" title="拖动调整宽度">↔</button>
              <button type="button" data-room-edge="rear" aria-label="拖动后边缘调整进深" title="拖动调整进深">↕</button>
            </div>
            <div id="bumi-actions" class="bumi-actions" role="group" aria-label="小布米动作" hidden>
              <button type="button" data-rc-pose="dance">跳舞</button>
              <button type="button" data-rc-pose="wave">挥手</button>
              <button type="button" data-rc-pose="handshake">握手</button>
              <button type="button" data-rc-pose="cheer">欢呼</button>
            </div>
            <div class="mi-remote" role="group" aria-label="小米蓝牙遥控器">
              <div class="mi-led" id="mi-led"></div>
              <div class="mi-ring">
                <button type="button" class="mi-up" data-rc-dir="up" aria-label="前进">▲</button>
                <button type="button" class="mi-left" data-rc-dir="left" aria-label="左转，双击左移">◀</button>
                <button type="button" class="mi-ok" data-rc-pose="wave" aria-label="挥手打招呼">●</button>
                <button type="button" class="mi-right" data-rc-dir="right" aria-label="右转，双击右移">▶</button>
                <button type="button" class="mi-down" data-rc-dir="down" aria-label="后退">▼</button>
              </div>
              <div class="mi-subbtns">
                <button type="button" data-rc-pose="tilt" title="歪头示弱请教">🤔</button>
                <button type="button" data-rc-pose="dance" title="庆祝跳舞">🎉</button>
                <button type="button" data-rc-pose="reset" title="回到初始位置">↺</button>
                <button type="button" id="bumi-actions-toggle" aria-controls="bumi-actions" aria-expanded="false" aria-label="小布米动作菜单">⋯</button>
              </div>
            </div>
          </div>
          <aside id="classroom-calibration" class="classroom-layout" aria-label="初始位置校准" hidden>
            <div class="classroom-layout-scroll">
              <h2>初始位置校准</h2>
              <p>让实体 Bumi 站稳，放下实体遥控器。</p>
              <button type="button" id="classroom-calibration-camera">摄像头校准…</button>
              <h3>手动校准</h3>
              <p class="manual-help">点击地面放置虚拟 Bumi，或用按钮每次平移 0.1 个场景单位。教室前方为黑板。</p>
              <div class="calibration-steps">
                <button type="button" data-calibration-step="front">向前</button>
                <button type="button" data-calibration-step="back">向后</button>
                <button type="button" data-calibration-step="left">向左</button>
                <button type="button" data-calibration-step="right">向右</button>
                <button type="button" data-calibration-step="turn-left">左转 5°</button>
                <button type="button" data-calibration-step="turn-right">右转 5°</button>
              </div>
              <p id="classroom-calibration-status" role="status"></p>
              <div class="classroom-layout-actions">
                <button type="button" id="classroom-calibration-save">设为初始位置</button>
                <button type="button" id="classroom-calibration-cancel">取消</button>
              </div>
            </div>
          </aside>
          <aside id="classroom-layout" class="classroom-layout" aria-label="教室布置" hidden>
            <div class="classroom-layout-scroll">
              <p>在画面中拖动讲台以调整位置。</p>
              <form id="classroom-grid">
                <section class="classroom-capacity" aria-labelledby="classroom-capacity-heading">
                  <h2 id="classroom-capacity-heading">座位数量（当前 <span id="classroom-seat-count"></span> 个）</h2>
                  <div class="classroom-fields">
                    ${capacityFields.map(renderLayoutNumberField).join('')}
                  </div>
                  <div class="classroom-layout-actions">
                    <button type="button" id="classroom-layout-apply">应用布局</button>
                    <button type="button" id="classroom-layout-reset">恢复默认</button>
                  </div>
                </section>
                <details class="classroom-settings" name="classroom-settings">
                  <summary>尺寸与桌椅布局</summary>
                  <div class="classroom-fields">
                    ${roomFields.map(renderLayoutNumberField).join('')}
                    <label>拖动课桌<select name="deskDragMode"><option value="rows">整行</option><option value="columns">整列</option></select></label>
                    <label>桌面颜色<input name="deskColor" type="color"></label>
                  </div>
                </details>
              </form>
              <details class="classroom-settings" name="classroom-settings">
                <summary>单个座位</summary>
                <form id="classroom-seat">
                  <div class="classroom-fields">
                    <label>编号<select name="seatIndex"></select></label>
                    <label>类型<select name="kind"><option value="chair">椅子</option><option value="stool">凳子</option></select></label>
                    <label>X（左右）<input name="x" type="number" step="0.001" required></label>
                    <label>Z（前后）<input name="z" type="number" step="0.001" required></label>
                    <label>座位颜色<input name="color" type="color"></label>
                  </div>
                  <button type="button">应用座位</button>
                </form>
              </details>
            </div>
            <p id="classroom-layout-status" role="status"></p>
          </aside>
        </div>
        <p id="bumi-twin-status" role="status" aria-atomic="true">正在读取实体 Bumi 的状态…</p>
      </div>
    `;

    const stageEl = container.querySelector('#sim3d-stage');
    const ledEl = container.querySelector('#mi-led');
    const actions = container.querySelector('#bumi-actions');
    const actionToggle = container.querySelector('#bumi-actions-toggle');
    const layoutPanel = container.querySelector('#classroom-layout');
    const layoutScroll = layoutPanel.querySelector('.classroom-layout-scroll');
    const layoutToggle = container.querySelector('#classroom-layout-toggle');
    const calibrationPanel = container.querySelector('#classroom-calibration');
    const calibrationToggle = container.querySelector('#classroom-calibrate');
    const twinStatus = container.querySelector('#bumi-twin-status');
    let camMode = 'overview';
    const held = new Map();
    let direction = null;
    let remoteMotion = null;
    let robotDrag = null;
    let dragTargetYaw = null;
    let pendingTurn = null;
    let pulse = null;
    let flashTimer;
    let forwardSpeed = 0, sideSpeed = 0, turnSpeed = 0;
    let footstepsActive = false;
    let finishRobotDrag = () => {};
    let cancelRobotDrag = () => {};

    function flashRemote() {
      state.remoteFlash = 0.35;
      ledEl?.classList.add('on');
      clearTimeout(flashTimer);
      flashTimer = setTimeout(() => ledEl?.classList.remove('on'), 220);
    }

    function clearPendingTurn() {
      if (pendingTurn) clearTimeout(pendingTurn.timer);
      pendingTurn = null;
    }

    function pressDirection(dir, source) {
      if (robotDrag || remoteMotion || held.has(source) || !actions.hidden || !layoutPanel.hidden || !calibrationPanel.hidden) return false;
      dragTargetYaw = null;
      held.set(source, dir);
      state.targetX = state.targetZ = null;
      flashRemote();
      if (held.size > 1) {
        if (direction !== dir) {
          direction = pulse = null;
          clearPendingTurn();
        }
        return true;
      }
      pulse = null;
      direction = dir;
      const now = performance.now();
      const doubleTap = pendingTurn?.dir === dir && now <= pendingTurn.deadline;
      clearPendingTurn();
      if (doubleTap) {
        direction = null;
        pulse = { axis: 'side', speed: turnSign(dir) * bumiSideSpeed, remaining: 0.37 };
      } else if (isTurn(dir)) {
        // A held button commits early. Only a released tap needs the full double-tap window.
        pendingTurn = { dir, deadline: now + doublePressMs, timer: setTimeout(clearPendingTurn, turnHoldMs) };
      }
      return true;
    }

    function releaseDirection(source) {
      if (!held.delete(source) || held.size || !direction) return;
      const dir = direction;
      direction = null;
      if (pendingTurn) {
        const { deadline } = pendingTurn;
        clearTimeout(pendingTurn.timer);
        pendingTurn.timer = setTimeout(() => {
          pendingTurn = null;
          pulse = { axis: 'turn', speed: turnSign(dir) * bumiTurnSpeed, remaining: 0.25 };
        }, Math.max(0, deadline - performance.now()));
      } else {
        // The confirmed command can end before its first render. Preserve a small impulse.
        if (isTurn(dir) && turnSpeed === 0) turnSpeed = turnSign(dir) * bumiTurnSpeed * 0.18;
        if (!isTurn(dir) && forwardSpeed === 0) forwardSpeed = strideSpeed(dir) * 0.18;
      }
    }

    function stopFootsteps() {
      footstepsActive = false;
      onFootstepsStopped?.();
    }

    function stopInput() {
      cancelRobotDrag();
      held.clear();
      clearPendingTurn();
      direction = pulse = null;
      remoteMotion = null;
      forwardSpeed = sideSpeed = turnSpeed = 0;
      state.targetX = state.targetZ = null;
      stopFootsteps();
    }

    function setRemoteMotion(motion) {
      if (!motion) {
        remoteMotion = null;
        return;
      }
      if (robotDrag || !Object.prototype.hasOwnProperty.call(remoteMotionVectors, motion) || !actions.hidden || !layoutPanel.hidden || !calibrationPanel.hidden) return;
      dragTargetYaw = null;
      if (!remoteMotion) {
        held.clear();
        clearPendingTurn();
        direction = pulse = null;
        flashRemote();
      }
      state.targetX = state.targetZ = null;
      remoteMotion = remoteMotionVectors[motion];
    }

    function startPose(pose) {
      state.pose = pose;
      state.poseTime = 0;
    }

    function stopAction() {
      stopInput();
      startPose('');
      state.resetMotion = true;
      onActionStop?.();
    }

    function resetRobot({ x, z, yaw = Math.PI }) {
      stopInput();
      state.rx = x; state.rz = z; state.ry = yaw;
      state.resetMotion = true;
      startPose('');
    }

    function showActions(open) {
      if (open === !actions.hidden) return;
      stopAction();
      actions.hidden = !open;
      actionToggle.setAttribute('aria-expanded', String(open));
      if (open) {
        simCtrl?.positionActions();
        actions.querySelector('button').focus({ preventScroll: true });
      }
      else {
        actionToggle.focus({ preventScroll: true });
        onActionsClosed?.();
      }
    }
    actionToggle.addEventListener('click', () => { if (calibrationPanel.hidden) showActions(actions.hidden); });

    // The on-screen controller also supports a short press and press-and-hold.
    container.querySelectorAll('[data-rc-dir]').forEach(btn => {
      const dir = btn.dataset.rcDir;
      btn.addEventListener('pointerdown', e => {
        if (e.button !== 0 || !pressDirection(dir, e.pointerId)) return;
        e.preventDefault();
        btn.setPointerCapture(e.pointerId);
      });
      btn.addEventListener('pointerup', e => releaseDirection(e.pointerId));
      for (const type of ['pointercancel', 'lostpointercapture']) {
        btn.addEventListener(type, e => { if (held.has(e.pointerId)) stopInput(); });
      }
      btn.addEventListener('click', e => {
        // Keyboard and assistive technology activate buttons without pointer events.
        if (e.detail === 0 && pressDirection(dir, btn)) {
          releaseDirection(btn);
          if (!isTurn(dir) && !held.size) pulse = { axis: 'forward', speed: strideSpeed(dir), remaining: 0.15 };
        }
      });
    });

    container.querySelectorAll('[data-rc-pose]').forEach(btn => {
      btn.addEventListener('click', () => {
        if (!layoutPanel.hidden || !calibrationPanel.hidden) return;
        const p = btn.dataset.rcPose;
        finishRobotDrag();
        if (!actions.hidden) showActions(false);
        flashRemote();
        if (p === 'reset') {
          simCtrl?.changeScene?.(simCtrl.scene, true);
        } else {
          stopInput();
          startPose(p);
          if (p === 'wave') onWave?.();
        }
      });
    });

    const onKeyDown = e => {
      if (e.altKey || e.ctrlKey || e.metaKey || e.target.matches?.('input,textarea,select')) return;
      const dir = directionKeys[e.code];
      if (!dir || robotDrag || !actions.hidden || !layoutPanel.hidden || !calibrationPanel.hidden) return;
      const rect = stageEl.getBoundingClientRect();
      if (rect.bottom < 0 || rect.top > window.innerHeight) return;
      e.preventDefault();
      if (!e.repeat) pressDirection(dir, e.code);
    };
    const onKeyUp = e => releaseDirection(e.code);
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);

    let simCtrl = null;
    const T = window.THREE;
    let glOk = false;
    if (T) {
      try {
        const testCanvas = document.createElement('canvas');
        glOk = Boolean(testCanvas.getContext('webgl') || testCanvas.getContext('experimental-webgl'));
      } catch { glOk = false; }
    }

    let syncSceneMode = () => {};

    if (!T || !glOk) {
      simCtrl = mount2DFallback(stageEl, state);
    } else {
      // ==================== REAL THREE.JS 3D CLASSROOM ====================
      const renderer = new T.WebGLRenderer({ antialias: true, powerPreference: 'high-performance' });
      renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
      renderer.shadowMap.enabled = true;
      renderer.shadowMap.type = T.PCFSoftShadowMap;
      renderer.domElement.className = 'sim-canvas';
      stageEl.insertBefore(renderer.domElement, stageEl.firstChild);

      const scene = new T.Scene();
      scene.name = 'classroom';
      let sandbox;
      let inSandbox = false;
      let classroomPose, sandboxPose;
      scene.background = new T.Color(0xe8eef2);

      const camera = new T.PerspectiveCamera(40, 16 / 9, 0.1, 60);
      camera.position.set(0, 5.2, 6.9);
      const firstPersonCamera = new T.PerspectiveCamera(60, 16 / 9, 0.05, 60);
      let activeCamera = camera;

      const controls = T.OrbitControls ? new T.OrbitControls(camera, renderer.domElement) : null;
      if (controls) {
        controls.enableDamping = true;
        controls.dampingFactor = 0.08;
        controls.target.set(0, 0.85, -0.3);
        controls.minDistance = 2.8;
        controls.maxDistance = 12.5;
        controls.maxPolarAngle = Math.PI * 0.46;
        controls.minAzimuthAngle = -Math.PI * 0.48;
        controls.maxAzimuthAngle = Math.PI * 0.48;
      }

      // Warm daylight classroom illumination
      scene.add(new T.HemisphereLight(0xfffaf0, 0x9c8c76, 0.78));
      const sun = new T.DirectionalLight(0xfff3dc, 0.72);
      sun.position.set(-5.5, 8.5, 4.5);
      sun.castShadow = true;
      sun.shadow.mapSize.set(1024, 1024);
      sun.shadow.camera.near = 1;
      scene.add(sun);

      const matCache = new Map();
      const mat = (hex, rough = 0.75, metal = 0.04) => {
        const key = `${hex}-${rough}-${metal}`;
        if (!matCache.has(key)) matCache.set(key, new T.MeshStandardMaterial({ color: hex, roughness: rough, metalness: metal }));
        return matCache.get(key);
      };
      const boxGeo = new T.BoxGeometry(1, 1, 1);
      const cylGeo = new T.CylinderGeometry(1, 1, 1, 18);
      const sphGeo = new T.SphereGeometry(1, 20, 16);

      const addMesh = (parent, geo, color, x, y, z, sx, sy, sz, cast = true) => {
        const m = new T.Mesh(geo, mat(color));
        m.position.set(x, y, z);
        m.scale.set(sx, sy, sz);
        m.castShadow = cast;
        m.receiveShadow = true;
        parent.add(m);
        return m;
      };
      const addBox = (p, c, x, y, z, w, h, d, cast = true) => addMesh(p, boxGeo, c, x, y, z, w, h, d, cast);
      const addCyl = (p, c, x, y, z, r, h, cast = true) => addMesh(p, cylGeo, c, x, y, z, r, h, r, cast);
      const addSph = (p, c, x, y, z, rx, ry, rz, cast = true) => addMesh(p, sphGeo, c, x, y, z, rx, ry, rz, cast);

      // Human characters face +Z. Their mesh sizes are in classroom units, like the furniture.
      const skin = 0xf2c29b;
      const trousers = 0x334155;
      const limbGeometries = new Map();
      const limbWidths = [0, 0.95, 1, 0.94, 0.85, 0.77, 0.73, 0.76, 0.70, 0.61, 0];
      const humanShoe = moldedShell([
        [0, 0.042, 0.079, 0.030], [0.010, 0.047, 0.086, 0.029],
        [0.026, 0.047, 0.085, 0.029], [0.046, 0.041, 0.064, 0.013],
        [0.067, 0.032, 0.036, -0.006]
      ], 0.72);
      const faceShape = moldedShell([
        [0.004, 0.025, 0.036, 0.027], [0.020, 0.048, 0.048, 0.020],
        [0.046, 0.065, 0.068, 0.010], [0.080, 0.076, 0.082, 0.005],
        [0.111, 0.077, 0.086, 0.004], [0.147, 0.079, 0.089, -0.002],
        [0.176, 0.074, 0.085, -0.006], [0.201, 0.056, 0.066, -0.010],
        [0.218, 0.029, 0.035, -0.010], [0.224, 0.002, 0.003, -0.008]
      ]);
      const hairCap = new T.SphereGeometry(1, 28, 14, 0, Math.PI * 2, 0, Math.PI / 2);
      const hairPoints = hairCap.attributes.position;
      for (let i = 0; i < hairPoints.count; i++) {
        const angle = Math.atan2(hairPoints.getX(i), hairPoints.getZ(i));
        const front = Math.cos(angle), side = Math.sin(angle);
        const hairline = 1.16 + (1 - front) * 0.46 + side * 0.085;
        const pitch = Math.acos(hairPoints.getY(i)) * hairline / (Math.PI / 2);
        hairPoints.setXYZ(i, 0.085 * Math.sin(pitch) * side,
          0.125 + 0.106 * Math.cos(pitch), -0.004 + 0.105 * Math.sin(pitch) * front);
      }
      hairCap.computeVertexNormals();
      const headGeometries = new Map();
      const faceDetail = new T.SphereGeometry(1, 12, 10);
      const headMaterial = new T.MeshStandardMaterial({ vertexColors: true, roughness: 0.75, metalness: 0.04 });

      function clothedLimb(parent, color, points, width) {
        const key = JSON.stringify([points, width]);
        let geometry = limbGeometries.get(key);
        if (!geometry) {
          const path = new T.CatmullRomCurve3(points.map(point => new T.Vector3(...point)));
          const rows = 20, sides = 12;
          geometry = new T.TubeGeometry(path, rows, 1, sides, false);
          const positions = geometry.attributes.position;
          const point = new T.Vector3();
          for (let row = 0; row <= rows; row++) {
            const t = row / rows;
            const section = t * (limbWidths.length - 1);
            const i = Math.min(Math.floor(section), limbWidths.length - 2);
            const radius = width * T.MathUtils.lerp(limbWidths[i], limbWidths[i + 1], section - i);
            const center = path.getPointAt(t);
            for (let side = 0; side <= sides; side++) {
              const index = row * (sides + 1) + side;
              point.fromBufferAttribute(positions, index).sub(center).multiplyScalar(radius).add(center);
              positions.setXYZ(index, point.x, point.y, point.z);
            }
          }
          limbGeometries.set(key, geometry);
        }
        return part(parent, geometry, mat(color));
      }

      function headGeometry(hair, style) {
        const key = `${hair}:${style}`;
        const cached = headGeometries.get(key);
        if (cached) return cached;
        const pieces = new T.Group();
        const detail = (...args) => addMesh(pieces, faceDetail, ...args);
        part(pieces, faceShape, mat(skin));
        part(pieces, hairCap, mat(hair));
        for (const side of [-1, 1]) {
          detail(skin, side * 0.075, 0.093, -0.004, 0.012, 0.023, 0.015);
          detail(0x352827, side * 0.032, 0.112, 0.083, 0.011, 0.005, 0.005);
          detail(hair, side * 0.033, 0.125, 0.082, 0.013, 0.0028, 0.004);
          if (style === 'pigtails') {
            detail(0x475569, side * 0.077, 0.098, -0.057, 0.015, 0.014, 0.016);
            const tail = detail(hair, side * 0.086, 0.061, -0.066, 0.022, 0.046, 0.023);
            tail.rotation.z = side * 0.28;
          }
        }
        detail(skin, 0, 0.088, 0.089, 0.015, 0.024, 0.014);
        detail(0xa56b57, 0, 0.055, 0.077, 0.015, 0.0025, 0.0035);
        if (style === 'bun') detail(hair, 0, 0.075, -0.093, 0.044, 0.041, 0.037);

        // The facial features and hair turn together. Draw them once per head.
        const positions = [], normals = [], colors = [], indices = [];
        const vertex = new T.Vector3();
        const normalMatrix = new T.Matrix3();
        for (const mesh of pieces.children) {
          const offset = positions.length / 3;
          const { position, normal } = mesh.geometry.attributes;
          const { r, g, b } = mesh.material.color;
          mesh.updateMatrix();
          normalMatrix.getNormalMatrix(mesh.matrix);
          for (let i = 0; i < position.count; i++) {
            vertex.fromBufferAttribute(position, i).applyMatrix4(mesh.matrix);
            positions.push(vertex.x, vertex.y, vertex.z);
            vertex.fromBufferAttribute(normal, i).applyMatrix3(normalMatrix).normalize();
            normals.push(vertex.x, vertex.y, vertex.z);
            colors.push(r, g, b);
          }
          for (const index of mesh.geometry.index.array) indices.push(offset + index);
        }
        const geometry = new T.BufferGeometry();
        geometry.setAttribute('position', new T.Float32BufferAttribute(positions, 3));
        geometry.setAttribute('normal', new T.Float32BufferAttribute(normals, 3));
        geometry.setAttribute('color', new T.Float32BufferAttribute(colors, 3));
        geometry.setIndex(indices);
        headGeometries.set(key, geometry);
        return geometry;
      }

      function humanHead(parent, name, y, z, scale, hair, style) {
        const head = part(parent, headGeometry(hair, style), headMaterial, 0, y, z);
        head.name = name;
        head.scale.setScalar(scale);
        return head;
      }

      // Upper-primary pupils are about 1.4 classroom units tall with their legs straight.
      const studentHipHeight = seatHeight + 0.052;
      const studentRestArmPitch = -0.065;
      const studentShirt = moldedShell([
        [-0.035, 0.101, 0.070], [0.005, 0.133, 0.089], [0.079, 0.126, 0.081],
        [0.179, 0.131, 0.086], [0.261, 0.154, 0.095, 0.004],
        [0.325, 0.166, 0.090], [0.356, 0.147, 0.075], [0.395, 0.047, 0.045]
      ], 0.8);

      function seatStudent(avatar, profile) {
        const body = new T.Group();
        body.rotation.y = Math.PI; // The desks are toward classroom -Z.
        avatar.add(body);
        addSph(body, trousers, 0, studentHipHeight, 0.010, 0.142, 0.052, 0.089).name = 'student-hips';
        for (const side of [-1, 1]) {
          const x = side * 0.084;
          const knee = [x * 1.18, 0.391, 0.356], ankle = [x * 1.23, 0.034, 0.388];
          clothedLimb(body, trousers, [[x, studentHipHeight, 0.010], [x, 0.429, 0.168], knee,
            [ankle[0], 0.225, 0.386], ankle], 0.061).name = 'student-leg';
          const foot = part(body, humanShoe, mat(0x27313e), ankle[0], 0, ankle[2]);
          foot.name = 'student-shoe';
          foot.scale.set(1.07, 1.06, 1.09);
          foot.rotation.y = side * 0.07;
        }

        const torso = new T.Group();
        torso.position.y = studentHipHeight;
        body.add(torso);
        part(torso, studentShirt, mat(profile.shirt));
        addSph(torso, skin, 0, 0.411, 0.008, 0.037, 0.047, 0.037);
        for (const side of [-1, 1]) {
          addSph(torso, 0xc22727, side * 0.025, 0.354, 0.074, 0.012, 0.044, 0.009).rotation.z = -side * 0.49;
        }
        addSph(torso, 0xc22727, 0, 0.318, 0.087, 0.014, 0.017, 0.012);
        const head = humanHead(torso, 'student-head', 0.434, 0.012, 0.90, profile.hair, profile.girl ? 'pigtails' : 'short');

        function studentArm(side) {
          const arm = new T.Group();
          arm.position.set(side * 0.150, 0.339, 0.004);
          arm.rotation.x = studentRestArmPitch;
          torso.add(arm);
          const elbow = [side * 0.034, -0.183, 0.075];
          const wrist = [side * 0.015, -0.109, 0.268];
          clothedLimb(arm, profile.shirt, [[-side * 0.016, 0.018, -0.006],
            [side * 0.022, -0.081, 0.018], elbow, [side * 0.021, -0.114, 0.177], wrist], 0.053).name = 'student-sleeve';
          const grip = new T.Group();
          grip.position.set(wrist[0], -0.112, 0.291);
          arm.add(grip);
          addSph(grip, skin, 0, 0, 0, 0.027, 0.022, 0.045).rotation.x = -0.18;
          if (profile.shy && side === -1) {
            const pencil = new T.Group();
            pencil.name = 'shy-student-pencil';
            pencil.position.set(0, 0.007, 0.015);
            pencil.rotation.z = -0.95;
            grip.add(pencil);
            addCyl(pencil, 0xfacc15, 0, 0, 0, 0.0065, 0.124);
            const tip = new T.ConeGeometry(0.0065, 0.020, 12);
            addMesh(pencil, tip, 0x695241, 0, 0.071, 0, 1, 1, 1);
            addCyl(pencil, 0xf4a6a0, 0, -0.061, 0, 0.0067, 0.012);
          }
          return arm;
        }

        return { torso, head, rArm: studentArm(-1), lArm: studentArm(1) };
      }

      function makeChild(body, shirt, girl) {
        const hip = 0.705;
        addSph(body, trousers, 0, hip, 0, 0.136, 0.079, 0.091);
        part(body, studentShirt, mat(shirt), 0, hip);
        addSph(body, skin, 0, hip + 0.41, 0, 0.046, 0.06, 0.046);
        humanHead(body, 'student-head', hip + 0.434, 0.012, 1.03, 0x37241c, girl ? 'pigtails' : 'short');
        for (const side of [-1, 1]) {
          const x = side * 0.085;
          clothedLimb(body, trousers, [[x, hip + 0.05, 0], [x, 0.57, 0],
            [x * 1.11, 0.37, 0.018], [x * 1.16, 0.19, 0], [x * 1.24, 0.023, 0]], 0.067);
          part(body, humanShoe, mat(0x223857), x * 1.24).rotation.y = side * 0.09;
          clothedLimb(body, shirt, [[side * 0.12, 1.065, 0], [side * 0.171, 0.998, 0],
            [side * 0.203, 0.849, -0.014], [side * 0.215, 0.717, 0.031],
            [side * 0.213, 0.63, 0.048]], 0.049);
          addSph(body, skin, side * 0.213, 0.622, 0.048, 0.035, 0.057, 0.032);
        }
      }

      let layout = restoreLayout(savedLayout) ?? defaultLayout();
      let room = classroomGeometry(layout);
      let placements = furniturePositions(layout);
      const { roomWidth, roomDepth } = layout;

      // Wall groups anchor the fixtures while each wall surface follows the floor.
      const floor = addBox(scene, 0xd4ad7f, 0, -0.06, 0, roomWidth, 0.12, roomDepth, false);
      floor.name = 'classroom-floor';
      const floorSeams = [];
      for (let i = -5; i <= 5; i++) {
        floorSeams.push(addBox(scene, 0xb68b5c, 0, 0.003, 0, 0.03, 0.005, roomDepth, false));
      }
      const frontWall = new T.Group();
      const leftWall = new T.Group();
      const rightWall = new T.Group();
      frontWall.name = 'classroom-front-wall';
      leftWall.name = 'classroom-left-wall';
      rightWall.name = 'classroom-right-wall';
      scene.add(frontWall, leftWall, rightWall);
      const frontPanels = [
        addBox(frontWall, 0xf2ede1, 0, 2.1, 0.05, roomWidth, 4.2, 0.16, false),
        addBox(frontWall, 0xd8cab2, 0, 0.45, 0.14, roomWidth, 0.9, 0.05, false)
      ];
      const sidePanels = [
        addBox(leftWall, 0xeee9dc, 0.05, 2.1, 0, 0.16, 4.2, roomDepth, false),
        addBox(rightWall, 0xefeae0, -0.05, 2.1, 0, 0.16, 4.2, roomDepth, false),
        addBox(rightWall, 0xd8cab2, -0.14, 0.45, 0, 0.05, 0.9, roomDepth, false)
      ];
      const door = new T.Group();
      door.name = 'classroom-door';
      rightWall.add(door);
      addBox(door, 0x9c6b3c, -0.16, 1.15, 0, 0.07, 2.3, 1.08, false);
      addBox(door, 0xb9834f, -0.19, 1.12, 0, 0.05, 2.2, 0.96, false);
      addBox(door, 0xc8ecfa, -0.22, 1.62, 0, 0.03, 0.52, 0.44, false);
      const windows = [];
      for (let i = 0; i < 3; i++) {
        const window = new T.Group();
        window.name = `classroom-window-${i + 1}`;
        windows.push(window);
        leftWall.add(window);
        addBox(window, 0xc99663, 0.15, 2.25, 0, 0.08, 2.0, 1.75, false);
        const sky = new T.Mesh(boxGeo, new T.MeshBasicMaterial({ color: 0xc8ecfa }));
        sky.position.set(0.18, 2.25, 0);
        sky.scale.set(0.05, 1.82, 1.58);
        window.add(sky);
        addBox(window, 0xfaf6ee, 0.21, 2.25, 0, 0.04, 1.84, 0.04, false);
        addBox(window, 0xfaf6ee, 0.21, 2.25, 0, 0.04, 0.04, 1.6, false);
      }

      // 2. Green Chalkboard + Interactive Center Smartboard + Wooden Podium
      addBox(frontWall, 0x8b5e34, 0, 2.18, 0.16, 6.9, 2.05, 0.08); // Frame
      addBox(frontWall, 0x244e3b, 0, 2.18, 0.21, 6.72, 1.88, 0.05); // Green slate
      addBox(frontWall, 0x9c6b3c, 0, 1.15, 0.28, 6.9, 0.06, 0.18); // Chalk tray
      addBox(frontWall, 0xffffff, -2.4, 1.20, 0.30, 0.14, 0.03, 0.03); // Chalk
      addBox(frontWall, 0xfde047, -2.2, 1.20, 0.30, 0.12, 0.03, 0.03);
      addBox(frontWall, 0x334155, 2.5, 1.21, 0.30, 0.18, 0.06, 0.08); // Eraser

      // Center Smartboard bezel & dynamic CanvasTexture screen
      addBox(frontWall, 0x1e293b, 0, 2.20, 0.26, 3.46, 1.76, 0.06);
      const sbCanvas = document.createElement('canvas');
      sbCanvas.width = 640;
      sbCanvas.height = 320;
      const sbCtx = sbCanvas.getContext('2d');
      drawTelevision(sbCtx, 0, 0, sbCanvas.width, sbCanvas.height);
      const sbTex = new T.CanvasTexture(sbCanvas);
      const sbScreen = new T.Mesh(new T.PlaneGeometry(3.28, 1.60), new T.MeshBasicMaterial({ map: sbTex }));
      sbScreen.name = 'classroom-smartboard';
      sbScreen.position.set(0, 2.20, 0.30);
      frontWall.add(sbScreen);

      // Teacher's wooden podium on front-left + spare mask prop
      const podium = new T.Group();
      podium.name = 'classroom-podium';
      podium.userData.furniture = { kind: 'podium' };
      scene.add(podium);
      addBox(podium, 0xb57c49, 0, 0.52, 0, 1.05, 1.04, 0.62);
      addBox(podium, 0xd49b66, 0, 1.06, 0, 1.14, 0.07, 0.70);
      // Open teacher laptop on podium
      addBox(podium, 0x475569, -0.18, 1.11, 0.04, 0.38, 0.02, 0.26);
      const lid = addBox(podium, 0x334155, -0.18, 1.23, -0.09, 0.38, 0.24, 0.02);
      lid.rotation.x = -0.22;

      // Desks, chairs, and upper-primary students.
      const studentProfiles = [
        { hair: 0x29221e, shirt: 0x3b82f6, girl: false },
        { hair: 0x231f20, shirt: 0xef4444, girl: true },
        { hair: 0x2c221e, shirt: 0x0ea5e9, girl: false },
        { hair: 0x1f1a17, shirt: 0x10b981, girl: true },
        { hair: 0x29221e, shirt: 0xf59e0b, girl: false },
        { hair: 0x231f20, shirt: 0x8b5cf6, girl: true, shy: true },
        { hair: 0x2c221e, shirt: 0x2563eb, girl: true },
        { hair: 0x1f1a17, shirt: 0x14b8a6, girl: false }
      ];

      const deskMaterial = mat(layout.deskColor).clone();
      const mathProps = new T.Group();
      scene.add(mathProps);
      const landmarkColors = {
        '0:1': [0xdbeafe, 0x2563eb],
        '0:2': [0xfee2e2, 0xdc2626],
        '1:0': [0xdcfce7, 0x16a34a],
        '1:2': [0xfef3c7, 0xd97706]
      };
      const shySpotRing = new T.Mesh(
        new T.RingGeometry(0.24, 0.30, 28),
        new T.MeshBasicMaterial({ color: 0xa855f7, side: T.DoubleSide, transparent: true, opacity: 0.55 })
      );
      shySpotRing.name = 'shy-student-marker';
      shySpotRing.rotation.x = -Math.PI / 2;
      shySpotRing.position.set(0.69, 0.01, -0.39);
      const furnitureByCell = new Map();
      let furniture = [];

      function createFurniture(row, column) {
        const idx = row * defaultColumnCount + column;
        const d = { ...studentProfiles[idx % studentProfiles.length], shy: row === 1 && column === 1 };
        const dg = new T.Group();

        // Keep the cubby shallow and set it back from the pupil's knees.
        const desktopThickness = 0.04;
        const deskUnderside = desktopHeight - desktopThickness;
        for (const lx of [-0.38, 0.38]) {
          for (const lz of [-0.22, 0.22]) addCyl(dg, 0x64748b, lx, deskUnderside / 2, lz, 0.025, deskUnderside);
        }
        const cubbyHeight = 0.075;
        addBox(dg, 0x94a3b8, 0, deskUnderside - cubbyHeight / 2, -0.035, 0.78, cubbyHeight, 0.35).name = 'desk-cubby';
        const deskTop = addBox(dg, 0xdba670, 0, desktopHeight - desktopThickness / 2, 0,
          2 * deskSize.halfX, desktopThickness, 2 * deskSize.halfZ);
        deskTop.name = 'desk-surface';
        deskTop.material = deskMaterial;
        // Open white notebook & colorful pencil case on desk
        addBox(dg, 0xffffff, -0.08, desktopHeight + 0.0075, 0.01, 0.34, 0.015, 0.24);
        addBox(dg, d.shy ? 0x60a5fa : (idx % 2 ? 0xf472b6 : 0x34d399), 0.24, desktopHeight + 0.02, -0.06, 0.20, 0.04, 0.09);

        // The backrest is optional. The chair and stool share the same seat and legs.
        const seatGroup = new T.Group();
        const seatThickness = 0.035;
        const seatUnderside = seatHeight - seatThickness;
        for (const lx of [-0.20, 0.20]) {
          for (const lz of [-0.145, 0.145]) addCyl(seatGroup, 0x64748b, lx, seatUnderside / 2, lz, 0.022, seatUnderside);
        }
        const seatTop = addBox(seatGroup, 0xc68b53, 0, seatHeight - seatThickness / 2, 0,
          2 * seatSize.halfX, seatThickness, 2 * seatSize.halfZ);
        seatTop.name = 'seat-surface';
        seatTop.material = seatTop.material.clone();
        const backrest = new T.Group();
        backrest.name = 'seat-backrest';
        seatGroup.add(backrest);
        const backPanel = addBox(backrest, 0xc68b53, 0, 0.63, 0.145, 0.44, 0.25, 0.035);
        backPanel.material = seatTop.material;
        for (const lx of [-0.19, 0.19]) {
          addBox(backrest, 0x64748b, lx, seatHeight + 0.07, 0.145, 0.025, 0.16, 0.025);
        }

        const sg = new T.Group();
        sg.name = 'seated-student';
        seatGroup.add(sg);
        const student = seatStudent(sg, d);

        // Visual floating bubble above SHY student (pure pictorial icon, no text!)
        let bubble = null;
        if (d.shy) {
          const bc = document.createElement('canvas');
          bc.width = 128; bc.height = 128;
          const bctx = bc.getContext('2d');
          const btex = new T.CanvasTexture(bc);
          const sprite = new T.Sprite(new T.SpriteMaterial({ map: btex, transparent: true }));
          sprite.position.set(-0.25, 1.19, 0.06);
          sprite.scale.set(0.42, 0.42, 1);
          sg.add(sprite, shySpotRing);
          bubble = { bc, bctx, btex, sprite, active: null };
        }

        const colors = landmarkColors[`${row}:${column}`];
        const landmark = colors ? addLandmarkMini(dg, ...colors) : null;
        if (landmark) landmark.visible = state.mode === 'english';
        const scroll = addCyl(dg, 0xfef3c7, 0.18, desktopHeight + 0.025, 0.12, 0.025, 0.24);
        scroll.name = 'chinese-scroll';
        scroll.rotation.z = Math.PI / 2;
        scroll.visible = state.mode === 'chinese';
        return { deskGroup: dg, seatGroup, seatTop, backrest, landmark, scroll,
          student: { avatar: sg, shy: d.shy, ...student, bubble } };
      }

      function syncFurniture() {
        for (const { deskGroup, seatGroup } of furniture) scene.remove(deskGroup, seatGroup);
        furniture = placements.map(({ rowIndex, columnIndex }, index) => {
          const key = `${rowIndex}:${columnIndex}`;
          let item = furnitureByCell.get(key);
          if (!item) {
            item = createFurniture(rowIndex, columnIndex);
            furnitureByCell.set(key, item);
          }
          const { deskGroup, seatGroup, landmark, scroll } = item;
          deskGroup.name = `desk-${index + 1}`;
          deskGroup.userData.furniture = { kind: 'desk', index };
          seatGroup.name = `seat-${index + 1}`;
          seatGroup.userData.furniture = { kind: 'seat', index };
          if (landmark) landmark.visible = state.mode === 'english';
          scroll.visible = state.mode === 'chinese';
          scene.add(deskGroup, seatGroup);
          return item;
        });
      }

      function positionFurniture(positions) {
        furniture.forEach(({ deskGroup, seatGroup }, index) => {
          const { desk, seat } = positions[index];
          deskGroup.position.set(desk.x, 0, desk.z);
          seatGroup.position.set(seat.x, 0, seat.z);
        });
      }

      function renderLayout() {
        positionFurniture(placements);
        deskMaterial.color.set(layout.deskColor);
        furniture.forEach(({ seatTop, backrest, student }, index) => {
          const { seat } = placements[index];
          seatTop.material.color.set(seat.color);
          backrest.visible = seat.kind === 'chair';
          student.avatar.visible = index < layout.studentCount;
        });
      }
      syncFurniture();
      renderLayout();

      // Mode-specific 3D Classroom Props (zero text!)
      // English: 4 miniature 3D landmark models sitting on group desks
      function addLandmarkMini(deskGroup, color, roof) {
        const g = new T.Group();
        g.name = 'english-landmark';
        g.position.set(0, desktopHeight, -0.18);
        addBox(g, color, 0, 0.06, 0, 0.14, 0.12, 0.12);
        const cone = new T.Mesh(new T.ConeGeometry(0.11, 0.09, 4), mat(roof));
        cone.position.set(0, 0.16, 0);
        cone.rotation.y = Math.PI / 4;
        g.add(cone);
        deskGroup.add(g);
        return g;
      }

      const spareMask = addSph(podium, 0x86efac, 0.30, 1.13, 0, 0.11, 0.09, 0.11);

      // Math: Colorful 3D floor-tape coordinate grid in central aisle + 3D orange cones + 3D spinning gold star!
      const gridCenterZ = -2.25;
      for (let i = 0; i <= 4; i++) {
        const pos = -0.9 + i * 0.45;
        addBox(mathProps, 0x38bdf8, pos, 0.008, gridCenterZ, 0.03, 0.008, 1.8, false);
        addBox(mathProps, 0xfbbf24, 0, 0.008, gridCenterZ - 0.9 + i * 0.45, 1.8, 0.008, 0.03, false);
      }
      mathCones.forEach(c => {
        addBox(mathProps, 0xf97316, c.x, 0.02, c.z, 0.24, 0.03, 0.24);
        const cone = new T.Mesh(new T.ConeGeometry(0.095, 0.28, 16), mat(0xf97316));
        cone.position.set(c.x, 0.16, c.z);
        cone.castShadow = true;
        mathProps.add(cone);
        addCyl(mathProps, 0xffffff, c.x, 0.14, c.z, 0.065, 0.05, false);
      });
      const starGoal = new T.Mesh(new T.OctahedronGeometry(0.16, 0), mat(0xeab308, 0.35, 0.3));
      starGoal.position.set(mathGoal.x, 0.24, mathGoal.z);
      mathProps.add(starGoal);

      // Standing teacher in a cardigan and trousers, holding the remote in her right hand.
      const teacher = new T.Group();
      teacher.name = 'classroom-teacher';
      teacher.rotation.y = -Math.PI * 0.38; // facing diagonally toward students & central aisle
      scene.add(teacher);
      const cardigan = 0xb88352;
      part(teacher, moldedShell([
        [0.788, 0.116, 0.084], [0.832, 0.155, 0.098, -0.006],
        [0.889, 0.158, 0.101, -0.006], [0.955, 0.136, 0.087]
      ], 0.76), mat(trousers));
      for (const side of [-1, 1]) {
        const hip = [side * 0.081, 0.914, 0];
        const knee = [side * 0.087, 0.481, 0.026];
        const ankle = [side * 0.092, 0.042, side === 1 ? -0.028 : 0.028];
        clothedLimb(teacher, trousers, [hip, [side * 0.086, 0.715, 0.010], knee,
          [side * 0.090, 0.279, ankle[2] + 0.009], ankle], 0.082);
        const foot = part(teacher, humanShoe, mat(0x242833), ankle[0], 0, ankle[2]);
        foot.scale.set(1.17, 1.31, 1.29);
        foot.rotation.y = side * 0.09;
      }
      part(teacher, moldedShell([
        [0.890, 0.145, 0.090], [0.918, 0.150, 0.093], [0.997, 0.137, 0.084],
        [1.077, 0.131, 0.086], [1.165, 0.140, 0.097, 0.004], [1.258, 0.157, 0.100, 0.010],
        [1.339, 0.169, 0.092, 0.003], [1.381, 0.151, 0.073], [1.411, 0.098, 0.053],
        [1.428, 0.052, 0.047, 0.006]
      ], 0.79), mat(cardigan));
      part(teacher, moldedShell([
        [1.145, 0.009, 0.013, 0.087], [1.202, 0.024, 0.017, 0.099],
        [1.265, 0.036, 0.015, 0.100], [1.333, 0.050, 0.016, 0.088],
        [1.379, 0.057, 0.018, 0.066], [1.415, 0.039, 0.024, 0.043],
        [1.432, 0.038, 0.025, 0.021]
      ], 0.64), mat(0xfefce8));
      addSph(teacher, skin, 0, 1.444, 0.010, 0.043, 0.053, 0.041);
      humanHead(teacher, 'teacher-head', 1.459, 0.014, 1, 0x241c18, 'bun');

      clothedLimb(teacher, cardigan, [[0.128, 1.391, 0], [0.182, 1.309, 0],
        [0.210, 1.093, 0.015], [0.203, 0.963, 0.026], [0.197, 0.837, 0.044]], 0.058);
      addSph(teacher, skin, 0.194, 0.796, 0.047, 0.027, 0.075, 0.026).rotation.z = -0.08;

      clothedLimb(teacher, cardigan, [[-0.128, 1.391, 0], [-0.181, 1.303, 0],
        [-0.208, 1.107, 0.074], [-0.173, 1.095, 0.190], [-0.137, 1.092, 0.281]], 0.058);
      addSph(teacher, skin, -0.124, 1.088, 0.318, 0.034, 0.028, 0.064).rotation.y = 0.24;
      addSph(teacher, skin, -0.098, 1.117, 0.309, 0.020, 0.013, 0.028).rotation.y = -0.4;
      const teacherRemote = new T.Group();
      teacherRemote.name = 'teacher-remote';
      teacherRemote.position.set(-0.128, 1.120, 0.337);
      teacherRemote.rotation.y = 0.24;
      teacher.add(teacherRemote);
      addBox(teacherRemote, 0x111827, 0, 0, 0, 0.046, 0.014, 0.134);
      addCyl(teacherRemote, 0x475569, 0, 0.008, 0.020, 0.012, 0.004);
      // Expanding cyan signal ring around the teacher's remote when pressed
      const signalRing = new T.Mesh(
        new T.RingGeometry(0.08, 0.12, 24),
        new T.MeshBasicMaterial({ color: 0x38bdf8, side: T.DoubleSide, transparent: true, opacity: 0 })
      );
      signalRing.rotation.x = -Math.PI / 2;
      signalRing.position.y = 0.020;
      teacherRemote.add(signalRing);

      function positionPodium({ x, z }) {
        podium.position.set(x, 0, z);
      }

      let displayedRoom;
      function renderRoom(next) {
        displayedRoom = next;
        const { halfWidth, halfDepth, podium: podiumPosition, teacher: teacherPosition } = next;
        floor.scale.x = halfWidth * 2;
        floor.scale.z = halfDepth * 2;
        floorSeams.forEach((seam, index) => {
          seam.position.x = (index - 5) * 0.95 * floor.scale.x / roomWidthField.value;
          seam.scale.z = floor.scale.z;
        });
        frontWall.position.z = -halfDepth;
        leftWall.position.x = -halfWidth;
        rightWall.position.x = halfWidth;
        for (const panel of frontPanels) panel.scale.x = floor.scale.x;
        for (const panel of sidePanels) panel.scale.z = floor.scale.z;
        door.position.z = -halfDepth + 1.25;
        windows.forEach((item, index) => { item.position.z = (index - 1) * 2.4 * floor.scale.z / roomDepthField.value; });
        positionPodium(podiumPosition);
        teacher.position.set(teacherPosition.x, 0, teacherPosition.z);

        const shadowScale = Math.max(1, next.viewScale);
        Object.assign(sun.shadow.camera, {
          left: -6.5 * shadowScale, right: 6.5 * shadowScale,
          top: 6 * shadowScale, bottom: -6 * shadowScale, far: 22 * shadowScale
        });
        sun.shadow.camera.updateProjectionMatrix();
      }
      renderRoom(room);

      // Bumi's white shells sit over a narrow waist and exposed joint housings.
      const bumi = new T.Group();
      bumi.name = 'bumi';
      scene.add(bumi);
      const bBody = new T.Group();
      bumi.add(bBody);
      const waistHeight = 0.586;
      const bWaist = new T.Group();
      bWaist.name = 'bumi-waist';
      bWaist.position.y = waistHeight;
      bBody.add(bWaist);
      const bUpper = new T.Group();
      bUpper.position.y = -waistHeight;
      bWaist.add(bUpper);

      const porcelain = mat(0xecf0f4, 0.46, 0.035).clone();
      porcelain.emissive.setHex(0x151b21);
      const pearl = mat(0xe6e8eb, 0.45, 0.055);
      const alloy = mat(0xbac0c5, 0.48, 0.2);
      const graphite = mat(0x22262b, 0.43, 0.16);
      const rubber = mat(0x373a40, 0.83, 0.015);

      function part(parent, geometry, material, x = 0, y = 0, z = 0) {
        const mesh = new T.Mesh(geometry, material);
        mesh.position.set(x, y, z);
        mesh.castShadow = mesh.receiveShadow = true;
        parent.add(mesh);
        return mesh;
      }

      // Each horizontal section has its own width, depth and fore/aft center.
      // A lower exponent flattens the chest, visor or toe across the front.
      function moldedShell(sections, exponent = 1, ankleOpening = false) {
        const first = sections[0], last = sections[sections.length - 1];
        const rings = ankleOpening ? [...sections] : [[first[0], 0, 0, first[3]], ...sections];
        rings.push([last[0], 0, 0, last[3]]);
        const segments = 40;
        const positions = [], uv = [], indices = [];
        for (let row = 0; row < rings.length; row++) {
          const [height, width, depth, center = 0] = rings[row];
          for (let i = 0; i <= segments; i++) {
            const angle = (i / segments - 0.5) * 2 * Math.PI;
            const sin = Math.sin(angle), cos = Math.cos(angle);
            // Lift the lower front edge into an arch over the ankle linkage.
            const opening = ankleOpening ? Math.max(0, -0.128 - height) *
              T.MathUtils.smoothstep(cos, 0.60, 0.94) : 0;
            positions.push(width * Math.sign(sin) * Math.abs(sin) ** exponent, height + opening,
              center + depth * Math.sign(cos) * Math.abs(cos) ** exponent);
            uv.push(i / segments, (height - first[0]) / (last[0] - first[0]));
            if (row && i) {
              const d = row * (segments + 1) + i, b = d - segments - 1;
              indices.push(b - 1, b, d, b - 1, d, d - 1);
            }
          }
        }
        const geometry = new T.BufferGeometry();
        geometry.setAttribute('position', new T.Float32BufferAttribute(positions, 3));
        geometry.setAttribute('uv', new T.Float32BufferAttribute(uv, 2));
        geometry.setIndex(indices);
        geometry.computeVertexNormals();
        // The back seam uses two UVs at the same point. Give both the same normal.
        const normals = geometry.attributes.normal;
        const a = new T.Vector3(), b = new T.Vector3();
        for (let row = 0; row < rings.length; row++) {
          const start = row * (segments + 1), end = start + segments;
          a.fromBufferAttribute(normals, start).add(b.fromBufferAttribute(normals, end)).normalize();
          normals.setXYZ(start, a.x, a.y, a.z);
          normals.setXYZ(end, a.x, a.y, a.z);
        }
        return geometry;
      }

      function finish(material, width, height, paint) {
        const canvas = document.createElement('canvas');
        canvas.width = width;
        canvas.height = height;
        paint(canvas.getContext('2d'));
        const coated = material.clone();
        coated.map = new T.CanvasTexture(canvas);
        return coated;
      }

      const chestFinish = finish(porcelain, 1024, 512, ctx => {
        ctx.fillStyle = '#ffffff';
        ctx.fillRect(0, 0, 1024, 512);
        ctx.font = 'italic 24px Arial, sans-serif';
        ctx.textAlign = 'center';
        ctx.fillStyle = '#9ca1a5';
        ctx.fillText('bumi', 512, 184);
        for (let i = 0; i < 4; i++) {
          ctx.beginPath();
          ctx.ellipse(640 - i * 1.5, 338 + i * 10, 2.3, 5.8, -0.55, 0, Math.PI * 2);
          ctx.fillStyle = '#777c82';
          ctx.fill();
        }
      });
      const chest = moldedShell([
        [0.587, 0.062, 0.048], [0.590, 0.072, 0.054], [0.600, 0.079, 0.061],
        [0.633, 0.087, 0.066, 0.002], [0.680, 0.095, 0.070, 0.005],
        [0.724, 0.101, 0.074, 0.005], [0.751, 0.099, 0.073, 0.003],
        [0.770, 0.087, 0.064], [0.780, 0.069, 0.051], [0.785, 0.050, 0.042],
      ], 0.76);
      part(bUpper, chest, chestFinish);
      const waist = moldedShell([
        [0.463, 0.033, 0.034], [0.467, 0.043, 0.043], [0.482, 0.044, 0.045],
        [0.556, 0.043, 0.045], [0.578, 0.049, 0.048], [0.586, 0.052, 0.048],
      ], 0.83);
      part(bBody, waist, pearl);
      part(bBody, cylGeo, alloy, 0, waistHeight, 0).scale.set(0.050, 0.008, 0.046);

      const bHead = new T.Group();
      bHead.position.y = 0.786;
      bUpper.add(bHead);
      const helmet = moldedShell([
        [-0.013, 0.049, 0.046, -0.005], [0.000, 0.046, 0.042, -0.006],
        [0.020, 0.035, 0.045, -0.008], [0.042, 0.039, 0.054, -0.008],
        [0.077, 0.049, 0.067, -0.008], [0.104, 0.058, 0.074, -0.009],
        [0.121, 0.059, 0.075, -0.010], [0.138, 0.054, 0.066, -0.010],
        [0.149, 0.043, 0.052, -0.009], [0.155, 0.025, 0.032, -0.006],
        [0.156, 0.009, 0.014, -0.004],
      ]);
      part(bHead, helmet, porcelain);
      const face = moldedShell([
        [0.016, 0.016, 0.012, 0.042], [0.020, 0.027, 0.018, 0.043],
        [0.032, 0.035, 0.021, 0.044], [0.061, 0.044, 0.024, 0.047],
        [0.092, 0.050, 0.026, 0.048], [0.118, 0.050, 0.026, 0.049],
        [0.128, 0.049, 0.025, 0.049], [0.136, 0.046, 0.024, 0.048],
        [0.141, 0.042, 0.023, 0.046], [0.145, 0.036, 0.021, 0.044],
        [0.148, 0.027, 0.018, 0.043], [0.149, 0.019, 0.015, 0.042],
      ], 0.78);
      // Smoke tint and lower grille follow the molded surface around the chin.
      const glass = finish(mat(0xffffff, 0.18, 0.14), 512, 256, ctx => {
        const tint = ctx.createLinearGradient(160, 0, 255, 230);
        tint.addColorStop(0, '#36393d');
        tint.addColorStop(0.42, '#202327');
        tint.addColorStop(0.52, '#0e1014');
        tint.addColorStop(1, '#1c1e21');
        ctx.fillStyle = tint;
        ctx.fillRect(0, 0, 512, 256);
        // The upper optical window has a lighter smoke tint than the chin.
        const windowTint = ctx.createLinearGradient(198, 18, 305, 102);
        windowTint.addColorStop(0, '#54595f');
        windowTint.addColorStop(1, '#26292e');
        ctx.fillStyle = windowTint;
        ctx.beginPath();
        ctx.moveTo(190, 107);
        ctx.quadraticCurveTo(188, 30, 205, 16);
        ctx.bezierCurveTo(222, 7, 286, 7, 305, 22);
        ctx.quadraticCurveTo(320, 43, 317, 88);
        ctx.lineTo(305, 108);
        ctx.closePath();
        ctx.fill();
        ctx.strokeStyle = '#08090a';
        ctx.lineWidth = 3;
        for (let i = -3; i <= 3; i++) {
          ctx.beginPath();
          ctx.moveTo(256 + i * 6, 198);
          ctx.lineTo(257 + i * 6, 209);
          ctx.stroke();
        }
      });
      part(bHead, face, glass);
      const sensorRim = moldedShell([
        [-0.016, 0.027, 0.008], [-0.012, 0.038, 0.010], [-0.006, 0.043, 0.012],
        [0.006, 0.043, 0.012], [0.012, 0.039, 0.010], [0.015, 0.029, 0.008],
      ], 0.59);
      part(bHead, sensorRim, graphite, 0, 0.089, 0.070);
      const lens = part(bHead, sensorRim, mat(0x4e535a, 0.32, 0.09), 0, 0.091, 0.080);
      lens.scale.set(0.92, 0.56, 0.37);

      // The English class headband rests on the podium beside the laptop.
      const maskAlien = new T.Group();
      maskAlien.position.set(0.30, 1.041, 0);
      podium.add(maskAlien);
      const band = addMesh(maskAlien, new T.TorusGeometry(0.054, 0.004, 8, 24, Math.PI),
        0x358568, 0, 0.056, -0.014, 1, 1, 0.88);
      band.rotation.x = -Math.PI / 2;
      for (const side of [-1, 1]) {
        const stalk = addCyl(maskAlien, 0x358568, side * 0.044, 0.079, -0.043, 0.005, 0.048);
        stalk.rotation.z = -side * 0.27;
        addSph(maskAlien, 0x7dc8a3, side * 0.05, 0.104, -0.043, 0.010, 0.010, 0.010);
      }

      // Chinese class scholar hat and paper whiskers.
      const maskLibai = new T.Group();
      maskLibai.position.y = 0.075;
      bHead.add(maskLibai);
      addBox(maskLibai, 0xd4a373, 0, 0.076, -0.019, 0.118, 0.039, 0.111);
      addBox(maskLibai, 0xbc8a5f, 0, 0.104, -0.029, 0.088, 0.037, 0.081);
      for (const side of [-1, 1]) {
        addBox(maskLibai, 0xd4a373, side * 0.086, 0.073, -0.030, 0.057, 0.012, 0.031).rotation.z = -side * 0.2;
        addBox(maskLibai, 0xfef3c7, side * 0.048, -0.032, 0.061, 0.039, 0.009, 0.008).rotation.z = -side * 0.28;
      }

      // Math class badge and floor ring.
      const maskMath = new T.Group();
      bUpper.add(maskMath);
      addBox(maskMath, 0xfacc15, 0.049, 0.661, 0.069, 0.034, 0.019, 0.005).rotation.set(0.14, 0.26, 0);
      const mathRing = new T.Mesh(
        new T.RingGeometry(0.20, 0.24, 28),
        new T.MeshBasicMaterial({ color: 0x38bdf8, side: T.DoubleSide })
      );
      mathRing.rotation.x = -Math.PI / 2;
      mathRing.position.y = 0.012;
      bumi.add(mathRing);

      const twinRing = new T.Mesh(
        new T.RingGeometry(0.25, 0.28, 48),
        new T.MeshBasicMaterial({ side: T.DoubleSide })
      );
      twinRing.name = 'bumi-twin-ring';
      twinRing.rotation.x = -Math.PI / 2;
      twinRing.position.y = 0.014;
      twinRing.visible = false;
      bumi.add(twinRing);

      // Keep the motion pivots at the shoulders, elbows, hips, knees and ankles.
      const upperArm = moldedShell([
        [-0.115, 0.027, 0.026], [-0.112, 0.031, 0.030], [-0.042, 0.034, 0.031],
        [-0.009, 0.033, 0.034], [0.014, 0.030, 0.030], [0.026, 0.021, 0.022],
      ], 0.90);
      const forearm = moldedShell([
        [-0.116, 0.017, 0.018], [-0.113, 0.020, 0.020], [-0.064, 0.022, 0.024],
        [-0.030, 0.028, 0.028], [-0.012, 0.030, 0.029], [0.003, 0.027, 0.025],
      ]);
      // A beveled loop models the folded fingers around the visible palm opening.
      const fist = new T.Shape();
      fist.moveTo(-0.018, 0.014);
      fist.bezierCurveTo(-0.020, 0.029, 0.012, 0.028, 0.017, 0.014);
      fist.bezierCurveTo(0.023, 0.002, 0.022, -0.015, 0.015, -0.021);
      fist.bezierCurveTo(0.004, -0.028, -0.018, -0.024, -0.020, -0.014);
      fist.bezierCurveTo(-0.024, -0.003, -0.019, 0.004, -0.018, 0.014);
      const grip = new T.Path();
      grip.absellipse(-0.004, -0.007, 0.010, 0.010, 0, Math.PI * 2, false);
      fist.holes.push(grip);
      const hand = new T.ExtrudeGeometry(fist, {
        depth: 0.018, bevelEnabled: true, bevelThickness: 0.005, bevelSize: 0.003,
        bevelSegments: 4, curveSegments: 16,
      });
      hand.translate(0, 0, -0.009);
      const thigh = moldedShell([
        [-0.168, 0.029, 0.032], [-0.163, 0.034, 0.035], [-0.108, 0.035, 0.039],
        [-0.070, 0.039, 0.042], [-0.043, 0.044, 0.045], [-0.020, 0.043, 0.042],
        [-0.003, 0.034, 0.033], [0.006, 0.021, 0.024],
      ]);
      const hipFairing = moldedShell([
        [-0.050, 0.023, 0.032, 0.007], [-0.033, 0.030, 0.043, 0.005],
        [-0.012, 0.034, 0.047], [0.018, 0.035, 0.046, -0.002],
        [0.037, 0.029, 0.038, -0.002], [0.051, 0.016, 0.022, -0.003],
      ]);
      const thighFinish = finish(porcelain, 512, 512, ctx => {
        ctx.fillStyle = '#fff';
        ctx.fillRect(0, 0, 512, 512);
        ctx.fillStyle = '#a4a8ad';
        ctx.fillRect(0, 413, 512, 3);
      });
      const shin = moldedShell([
        [-0.213, 0.028, 0.032], [-0.201, 0.032, 0.034], [-0.157, 0.036, 0.036],
        [-0.084, 0.039, 0.039], [-0.040, 0.041, 0.042], [-0.018, 0.043, 0.044],
        [0.006, 0.040, 0.041], [0.018, 0.033, 0.036],
      ], 0.72, true);
      const shinFinish = finish(porcelain, 512, 512, ctx => {
        ctx.fillStyle = '#fff';
        ctx.fillRect(0, 0, 512, 512);
        for (const flank of [144, 368]) {
          for (const y of [116, 340, 465]) {
            ctx.fillStyle = '#85898e';
            ctx.beginPath();
            ctx.ellipse(flank, y, 3, 4, 0, 0, Math.PI * 2);
            ctx.fill();
          }
        }
      });
      shinFinish.side = T.DoubleSide;
      shinFinish.shadowSide = T.BackSide;
      const ankleCarrier = moldedShell([
        [-0.237, 0.021, 0.014], [-0.223, 0.022, 0.018], [-0.205, 0.014, 0.014],
        [-0.180, 0.011, 0.012], [-0.148, 0.017, 0.014],
      ], 0.75);
      const shoe = moldedShell([
        [0.011, 0.038, 0.073, 0.019], [0.016, 0.040, 0.074, 0.019],
        [0.023, 0.039, 0.070, 0.018], [0.029, 0.037, 0.059, 0.012],
        [0.039, 0.032, 0.040, 0.001], [0.045, 0.028, 0.031, -0.004],
      ], 0.57);
      const sole = moldedShell([
        [0.002, 0.036, 0.071, 0.019], [0.005, 0.039, 0.074, 0.019],
        [0.011, 0.040, 0.075, 0.019], [0.014, 0.040, 0.074, 0.019],
      ], 0.57);

      const barrel = moldedShell([
        [-0.50, 0.84, 0.84], [-0.47, 0.95, 0.95], [-0.38, 1, 1],
        [0.38, 1, 1], [0.47, 0.95, 0.95], [0.50, 0.84, 0.84],
      ]);
      // The major joints have short cylindrical housings and flush circular covers.
      function joint(parent, x, y, z, radius, length, frontFacing = false) {
        const housing = part(parent, barrel, pearl, x, y, z);
        const covers = part(parent, cylGeo, porcelain, x, y, z);
        housing.scale.set(radius, length, radius);
        covers.scale.set(radius * 0.74, length + 0.0018, radius * 0.74);
        if (frontFacing) housing.rotation.x = covers.rotation.x = Math.PI / 2;
        else housing.rotation.z = covers.rotation.z = Math.PI / 2;
      }

      const makeLimb = (parent, x, y, upperLen) => {
        const pivot = new T.Group();
        const hinge = new T.Group();
        pivot.position.set(x, y, 0);
        hinge.position.y = -upperLen;
        parent.add(pivot);
        pivot.add(hinge);
        return { pivot, hinge };
      };
      const sideName = side => side > 0 ? 'left' : 'right';
      function makeArm(side) {
        const { pivot, hinge: elbow } = makeLimb(bUpper, side * 0.122, 0.749, 0.142);
        pivot.name = `bumi-shoulder-${sideName(side)}`;
        pivot.rotation.order = 'YXZ';
        elbow.name = `bumi-elbow-${sideName(side)}`;
        joint(pivot, 0, 0, 0, 0.034, 0.066, true);
        part(pivot, upperArm, porcelain, side * 0.004, -0.002);
        part(pivot, cylGeo, alloy, side * 0.004, -0.117).scale.set(0.026, 0.011, 0.026);
        joint(elbow, 0, 0, 0, 0.031, 0.061);
        part(elbow, forearm, porcelain);
        part(elbow, cylGeo, alloy, 0, -0.119).scale.set(0.016, 0.012, 0.016);
        const palm = part(elbow, hand, porcelain, 0, -0.141, 0.002);
        palm.scale.x = side;
        palm.rotation.y = side * 0.54;
        const thumb = part(palm, sphGeo, porcelain, -0.011, 0.002, 0.011);
        thumb.scale.set(0.008, 0.013, 0.008);
        thumb.rotation.z = -0.56;
        return { pivot, elbow };
      }
      const thighLength = 0.197;
      const shinLength = 0.230;
      const ankleHeight = 0.045;
      function makeLeg(side) {
        const { pivot, hinge: knee } = makeLimb(bBody, side * 0.074, 0.472, thighLength);
        pivot.name = `bumi-hip-${sideName(side)}`;
        pivot.rotation.order = 'ZXY';
        knee.name = `bumi-knee-${sideName(side)}`;
        joint(pivot, -side * 0.012, 0.014, 0, 0.046, 0.074);
        part(pivot, hipFairing, porcelain, side * 0.008, 0, 0);
        part(pivot, thigh, thighFinish, 0, -0.025, 0.002);
        joint(pivot, side * 0.002, -0.036, 0.010, 0.033, 0.074, true);
        joint(knee, 0, 0, 0, 0.035, 0.084);
        part(knee, shin, shinFinish, 0, -0.012, 0.001);
        // Two black ankle links are visible through the arch in the shin shell.
        part(knee, ankleCarrier, graphite, 0, 0, -0.009);
        for (const offset of [-0.012, 0.012]) {
          const link = part(knee, cylGeo, graphite, offset, -0.191, 0.013);
          link.scale.set(0.007, 0.108, 0.007);
          link.rotation.x = -0.14;
          link.rotation.z = offset < 0 ? -0.07 : 0.07;
        }
        const axle = part(knee, cylGeo, alloy, 0, -shinLength, 0.009);
        axle.rotation.z = Math.PI / 2;
        axle.scale.set(0.012, 0.042, 0.012);
        const ankle = new T.Group();
        ankle.name = `bumi-ankle-${sideName(side)}`;
        ankle.position.y = -shinLength;
        knee.add(ankle);
        part(ankle, sole, rubber, 0, -ankleHeight).name = 'bumi-sole';
        part(ankle, shoe, porcelain, 0, -ankleHeight).name = 'bumi-shoe';
        return { side, pivot, knee, ankle, foot: { x: 0, z: 0, yaw: 0, lift: 0 } };
      }
      // With +Z forward, +X is the robot's left.
      const bLeftArm = makeArm(1);
      const bRightArm = makeArm(-1);
      const legs = [makeLeg(1), makeLeg(-1)];
      const upAxis = new T.Vector3(0, 1, 0);
      const footYaw = new T.Quaternion();
      const maxLegReach = thighLength + shinLength - 0.0004;
      let swing = null;
      let nextLeg = null;
      let footstepPending = false;

      function stanceFoot(leg, x = state.rx, z = state.rz, yaw = state.ry) {
        const width = leg.pivot.position.x + (state.pose === 'dance' ? leg.side * 0.027 : 0);
        return {
          x: x + Math.cos(yaw) * width,
          z: z - Math.sin(yaw) * width,
          yaw: yaw + leg.side * 0.04,
          lift: 0,
        };
      }

      function projectedFoot(leg, travel, sideTravel, yawTravel) {
        const middleYaw = state.ry + yawTravel / 2;
        return stanceFoot(leg,
          state.rx + Math.sin(middleYaw) * travel + Math.cos(middleYaw) * sideTravel,
          state.rz + Math.cos(middleYaw) * travel - Math.sin(middleYaw) * sideTravel,
          state.ry + yawTravel);
      }

      function startStep(leg, forward, lateral, turn, moving) {
        const duration = moving ? 0.30 : 0.20;
        // Land ahead of the hips so the support foot can stay planted through
        // the next step. A discrete tap or side step has a known travel limit.
        const horizon = Math.min(duration + 0.08, (pulse?.remaining ?? Infinity) + driveStopTime / 2);
        swing = {
          leg, duration, elapsed: 0, moving,
          from: { ...leg.foot },
          to: projectedFoot(leg, forward * horizon, lateral * horizon, turn * horizon),
          height: forward ? 0.045 : moving ? 0.032 : 0.023,
        };
      }

      function restDistance(leg) {
        const rest = stanceFoot(leg);
        return Math.hypot(rest.x - leg.foot.x, rest.z - leg.foot.z, 0.075 * (rest.yaw - leg.foot.yaw));
      }

      function advanceFeet(dt, forward, lateral, turn, command) {
        const moving = Boolean(command.forward || command.side || command.turn);
        if (swing?.moving && !swing.planted && !moving) {
          // Finish the airborne step under the braking body, then gather the support foot.
          const { leg, duration, elapsed, lifted } = swing;
          const brakeDistance = (speed, max, time) => speed * Math.abs(speed) / max * time / 2;
          const to = projectedFoot(leg, brakeDistance(forward, bumiForwardSpeed, driveStopTime),
            brakeDistance(lateral, bumiSideSpeed, driveStopTime),
            brakeDistance(turn, bumiTurnSpeed, turnStopTime));
          const repositioning = Math.hypot(to.x - leg.foot.x, to.z - leg.foot.z,
            0.075 * (to.yaw - leg.foot.yaw)) > 0.015;
          swing = {
            leg, duration: T.MathUtils.clamp(duration - elapsed, 0.09, 0.20), elapsed: 0,
            from: { ...leg.foot }, to, settling: true, lifted,
            height: repositioning ? Math.max(0, 0.023 - leg.foot.lift) : 0,
          };
        }
        if (!swing && moving) {
          const turnDirection = command.side || command.turn;
          startStep(nextLeg ?? legs[turnDirection < 0 ? 1 : 0],
            (forward + command.forward) / 2, (lateral + command.side) / 2, (turn + command.turn) / 2, true);
        } else if (!swing) {
          const leftDistance = restDistance(legs[0]);
          const rightDistance = restDistance(legs[1]);
          if (Math.max(leftDistance, rightDistance) > 0.006) {
            startStep(legs[leftDistance >= rightDistance ? 0 : 1], 0, 0, 0, false);
          } else nextLeg = null;
        }
        if (!swing) {
          footstepsActive = false;
          return 0;
        }

        const { leg, from, to } = swing;
        swing.elapsed += dt;
        const progress = Math.min(1, swing.elapsed / swing.duration);
        const lift = Math.sin(Math.PI * progress);
        if (!swing.planted) {
          const travel = T.MathUtils.smootherstep(progress, 0, 1);
          leg.foot.lift = swing.height * lift ** 2 + (swing.settling ? from.lift * (1 - travel) : 0);
          if (leg.foot.lift > footContactHeight) swing.lifted = true;
          if (progress >= 0.5 && leg.foot.lift <= footContactHeight) {
            // Plant the sole in this frame, before the easing curve finishes.
            Object.assign(leg.foot, to);
            swing.planted = true;
            footstepPending = footstepsActive && swing.lifted;
          } else {
            leg.foot.x = T.MathUtils.lerp(from.x, to.x, travel);
            leg.foot.z = T.MathUtils.lerp(from.z, to.z, travel);
            leg.foot.yaw = T.MathUtils.lerp(from.yaw, to.yaw, travel);
          }
        }
        if (progress === 1) {
          swing = null;
          nextLeg = legs[leg.side > 0 ? 1 : 0];
        }
        return leg.side * lift;
      }

      function alignLeg({ pivot, knee, ankle, foot, x, z }, sinPitch, cosPitch) {
        const dx = x - bBody.position.x - pivot.position.x;
        const ankleY = ankleHeight + foot.lift - bBody.position.y;
        const down = pivot.position.y - (cosPitch * ankleY + sinPitch * z);
        const forward = cosPitch * z - sinPitch * ankleY;
        const sagittalDown = Math.hypot(dx, down);
        const distanceSquared = sagittalDown ** 2 + forward ** 2;
        const cosine = (distanceSquared - thighLength ** 2 - shinLength ** 2) / (2 * thighLength * shinLength);
        const flex = Math.acos(T.MathUtils.clamp(cosine, -1, 1));
        const hipPitch = -Math.atan2(forward, sagittalDown) -
          Math.atan2(shinLength * Math.sin(flex), thighLength + shinLength * Math.cos(flex));
        pivot.rotation.set(hipPitch, 0, Math.atan2(dx, down));
        knee.rotation.x = flex;
        // Cancel hip and knee rotation at the ankle to keep the sole level.
        footYaw.setFromAxisAngle(upAxis, foot.yaw - state.ry);
        ankle.quaternion.copy(bBody.quaternion).multiply(pivot.quaternion).multiply(knee.quaternion)
          .invert().multiply(footYaw);
      }

      function animateBumi(dt, forward, lateral, turn, command) {
        if (state.resetMotion) {
          for (const leg of legs) Object.assign(leg.foot, stanceFoot(leg));
          swing = nextLeg = null;
        }
        const moving = Boolean(forward || lateral || turn);
        if (moving && state.pose) startPose('');
        const preparingTurn = direction && pendingTurn ? turnSign(direction) : 0;
        const transfer = advanceFeet(dt, forward, lateral, turn, command);
        let shift = -transfer * 0.023 - preparingTurn * 0.012;
        let bodyHeight = -0.006 - Math.abs(transfer) * 0.013;
        let bodyPitch = forward * 0.08;
        let waistYaw = transfer * 0.055 + turn * 0.035;
        let waistRoll = 0;
        const armSwing = transfer * forward * 0.22;
        let leftPitch = armSwing, rightPitch = -armSwing;
        let leftRoll = 0.18, rightRoll = -0.18;
        let leftYaw = 0, rightYaw = 0;
        let leftElbow = -0.10, rightElbow = -0.10;

        if (state.pose) {
          state.poseTime += dt;
          const time = state.poseTime;
          const duration = poseDurations[state.pose];
          const amount = T.MathUtils.smootherstep(Math.min(time, duration - time), 0, 0.42);
          if (state.pose === 'wave') {
            // Raise the right upper arm to the side and wave from the elbow.
            rightPitch -= amount * 2.14;
            rightYaw -= amount * 1.19;
            rightElbow -= amount * (0.61 + 0.29 * Math.sin(time * 10));
          } else if (state.pose === 'handshake') {
            const pump = Math.sin(time * 8) * amount;
            rightPitch -= amount * 0.86 + pump * 0.055;
            rightYaw += amount * 0.14;
            rightRoll += amount * 0.10;
            rightElbow -= amount * 0.57 + pump * 0.18;
            leftPitch += amount * 0.16;
            bodyPitch += amount * 0.17;
            bodyHeight -= amount * 0.014;
            waistYaw += amount * 0.13;
            shift += amount * 0.013;
          } else if (state.pose === 'cheer') {
            const pump = amount * (0.5 - 0.5 * Math.cos(time * 9));
            leftPitch -= amount * 1.48 + pump * 0.56;
            rightPitch -= amount * 1.48 + pump * 0.56;
            leftYaw += amount * 0.37;
            rightYaw -= amount * 0.37;
            leftElbow -= amount * 0.72 - pump * 0.34;
            rightElbow -= amount * 0.72 - pump * 0.34;
            bodyHeight -= pump * 0.022;
          } else if (state.pose === 'dance') {
            // The Yingge demonstration uses a broad stance with alternating elbow accents.
            const beat = Math.sin(time * 6.4);
            waistYaw += amount * beat * 0.33;
            shift += amount * beat * 0.027;
            bodyHeight -= amount * (0.012 + 0.026 * Math.abs(beat));
            leftPitch -= amount * (0.48 + 0.49 * beat);
            rightPitch -= amount * (0.48 - 0.49 * beat);
            leftRoll += amount * (0.78 + 0.38 * beat);
            rightRoll -= amount * (0.78 - 0.38 * beat);
            leftElbow -= amount * (1.11 + 0.55 * beat);
            rightElbow -= amount * (1.11 - 0.55 * beat);
          } else if (state.pose === 'tilt') {
            shift += amount * 0.025;
            waistYaw += amount * 0.13;
            waistRoll -= amount * 0.10;
            rightPitch -= amount * 0.55;
            rightElbow -= amount * 0.64;
          }
          if (time >= duration) startPose('');
        }

        const blend = state.resetMotion ? 1 : 1 - Math.exp(-dt * 19);
        bBody.position.x = T.MathUtils.lerp(bBody.position.x, shift, blend);
        bBody.position.y = T.MathUtils.lerp(bBody.position.y, bodyHeight, blend);
        bBody.rotation.x = T.MathUtils.lerp(bBody.rotation.x, bodyPitch, blend);
        const sin = Math.sin(state.ry), cos = Math.cos(state.ry);
        const sinPitch = Math.sin(bBody.rotation.x), cosPitch = Math.cos(bBody.rotation.x);
        for (const leg of legs) {
          const dx = leg.foot.x - state.rx;
          const dz = leg.foot.z - state.rz;
          leg.x = cos * dx - sin * dz;
          leg.z = sin * dx + cos * dz;
          const lateralReach = leg.x - bBody.position.x - leg.pivot.position.x;
          const forwardReach = leg.z - sinPitch * leg.pivot.position.y;
          // Lower the hips if a long transient stride approaches full extension.
          const verticalReach = Math.sqrt(Math.max(0, maxLegReach ** 2 - lateralReach ** 2 - forwardReach ** 2));
          const maxHeight = ankleHeight + leg.foot.lift + verticalReach - cosPitch * leg.pivot.position.y;
          bBody.position.y = Math.min(bBody.position.y, maxHeight);
        }
        for (const leg of legs) alignLeg(leg, sinPitch, cosPitch);
        bWaist.rotation.y = T.MathUtils.lerp(bWaist.rotation.y, waistYaw, blend);
        bWaist.rotation.z = T.MathUtils.lerp(bWaist.rotation.z, waistRoll, blend);
        for (const [arm, pitch, yaw, roll, elbow] of [
          [bLeftArm, leftPitch, leftYaw, leftRoll, leftElbow],
          [bRightArm, rightPitch, rightYaw, rightRoll, rightElbow],
        ]) {
          const joint = arm.pivot.rotation;
          joint.x = T.MathUtils.lerp(joint.x, pitch, blend);
          joint.y = T.MathUtils.lerp(joint.y, yaw, blend);
          joint.z = T.MathUtils.lerp(joint.z, roll, blend);
          arm.elbow.rotation.x = T.MathUtils.lerp(arm.elbow.rotation.x, elbow, blend);
        }
        state.resetMotion = false;
      }

      // Click-target floor ring.
      const clickRing = new T.Mesh(
        new T.RingGeometry(0.16, 0.22, 24),
        new T.MeshBasicMaterial({ color: 0x10b981, side: T.DoubleSide, transparent: true, opacity: 0 })
      );
      clickRing.rotation.x = -Math.PI / 2;
      clickRing.position.y = 0.012;
      scene.add(clickRing);

      // Pure Pictorial Overhead Reaction Sprite for Bumi (drawn shapes, zero text!)
      const bEmoteCanvas = document.createElement('canvas');
      bEmoteCanvas.width = 128; bEmoteCanvas.height = 128;
      const bEmoteCtx = bEmoteCanvas.getContext('2d');
      const bEmoteTex = new T.CanvasTexture(bEmoteCanvas);
      const bEmote = new T.Sprite(new T.SpriteMaterial({ map: bEmoteTex, transparent: true }));
      bEmote.position.set(0, 1.18, 0);
      bEmote.scale.set(0.34, 0.34, 1);
      bumi.add(bEmote);
      let lastEmote = '';
      function setBumiEmote(kind) {
        if (lastEmote === kind) return;
        lastEmote = kind;
        bEmoteCtx.clearRect(0, 0, 128, 128);
        if (kind) {
          bEmoteCtx.fillStyle = 'rgba(255,255,255,0.95)';
          bEmoteCtx.beginPath();
          bEmoteCtx.arc(64, 60, 44, 0, Math.PI * 2);
          bEmoteCtx.fill();
          bEmoteCtx.strokeStyle = kind === 'bulb' ? '#f59e0b' : '#10b981';
          bEmoteCtx.lineWidth = 6;
          bEmoteCtx.stroke();
          if (kind === 'bulb') {
            // Curious glowing lightbulb shape
            bEmoteCtx.fillStyle = '#fbbf24';
            bEmoteCtx.beginPath();
            bEmoteCtx.arc(64, 52, 17, 0, Math.PI * 2);
            bEmoteCtx.fill();
            bEmoteCtx.fillStyle = '#64748b';
            bEmoteCtx.fillRect(56, 68, 16, 9);
          } else {
            // 5-point gold star shape
            bEmoteCtx.fillStyle = '#eab308';
            bEmoteCtx.beginPath();
            for (let i = 0; i < 10; i++) {
              const r = i % 2 === 0 ? 22 : 10;
              const a = (i * Math.PI) / 5 - Math.PI / 2;
              bEmoteCtx[i === 0 ? 'moveTo' : 'lineTo'](64 + Math.cos(a) * r, 60 + Math.sin(a) * r);
            }
            bEmoteCtx.closePath();
            bEmoteCtx.fill();
          }
        }
        bEmoteTex.needsUpdate = true;
      }

      function drawShyBubble(b, active) {
        if (b.active === active) return;
        b.active = active;
        b.bctx.clearRect(0, 0, 128, 128);
        b.bctx.fillStyle = active ? 'rgba(254, 249, 195, 0.96)' : 'rgba(243, 232, 255, 0.90)';
        b.bctx.beginPath();
        b.bctx.arc(64, 60, 44, 0, Math.PI * 2);
        b.bctx.fill();
        b.bctx.strokeStyle = active ? '#eab308' : '#a855f7';
        b.bctx.lineWidth = 5;
        b.bctx.stroke();
        if (active) {
          // Draw crisp little yellow pencil icon — student teaching Bumi!
          b.bctx.save();
          b.bctx.translate(64, 60);
          b.bctx.rotate(-0.6);
          b.bctx.fillStyle = '#eab308';
          b.bctx.fillRect(-8, -22, 16, 36);
          b.bctx.fillStyle = '#fde68a';
          b.bctx.beginPath();
          b.bctx.moveTo(-8, -22); b.bctx.lineTo(0, -36); b.bctx.lineTo(8, -22);
          b.bctx.fill();
          b.bctx.fillStyle = '#f43f5e';
          b.bctx.fillRect(-8, 14, 16, 8);
          b.bctx.restore();
        } else {
          // Three quiet purple dots (...) showing shyness
          b.bctx.fillStyle = '#7e22ce';
          for (const dx of [-18, 0, 18]) {
            b.bctx.beginPath(); b.bctx.arc(64 + dx, 60, 5.5, 0, Math.PI * 2); b.bctx.fill();
          }
        }
        b.btex.needsUpdate = true;
      }

      const canvas = renderer.domElement;
      const raycaster = new T.Raycaster();
      const pointer = new T.Vector2();
      const ground = new T.Plane(new T.Vector3(0, 1, 0), 0);
      const groundHit = new T.Vector3();
      const cameraButtons = container.querySelectorAll('[data-sim-cam]');
      const gridForm = container.querySelector('#classroom-grid');
      const seatForm = container.querySelector('#classroom-seat');
      const seatCount = container.querySelector('#classroom-seat-count');
      const layoutStatus = container.querySelector('#classroom-layout-status');
      const resizeHandles = container.querySelector('#classroom-resize-handles');
      const edgeButtons = Array.from(resizeHandles.querySelectorAll('button'));
      const selectedRing = new T.Mesh(
        new T.RingGeometry(0.32, 0.36, 28),
        new T.MeshBasicMaterial({ color: 0x067a5a, side: T.DoubleSide, transparent: true, opacity: 0.85 })
      );
      selectedRing.rotation.x = -Math.PI / 2;
      selectedRing.position.y = 0.016;
      selectedRing.visible = false;
      const groupMarkerGeometry = new T.PlaneGeometry(2 * deskSize.halfX + 0.16, 0.07);
      const groupMarkers = Array.from({ length: Math.max(rowCountField.max, columnCountField.max) }, () => {
        const marker = new T.Mesh(groupMarkerGeometry, selectedRing.material);
        marker.rotation.x = selectedRing.rotation.x;
        marker.visible = false;
        scene.add(marker);
        return marker;
      });

      const currentRobot = () => ({ x: state.rx, z: state.rz });
      let layoutMessage = '';
      let saveFailed = false;
      function report(message = layoutMessage) {
        layoutMessage = message;
        const status = saveFailed ? `${message}布局未能保存到本机。` : message;
        if (layoutStatus.textContent !== status) layoutStatus.textContent = status;
      }
      let selectedSeat = 0;
      let drag = null;
      let numberDrag = null;
      let downPt = null;

      function syncRowSpacing() {
        gridForm.elements.rowSpacing.value = uniformRowSpacing(layout) ?? '';
      }

      function syncGridForm() {
        syncRowSpacing();
        gridForm.elements.rowCount.value = layout.rows.length;
        gridForm.elements.columnCount.value = layout.columns.length;
        for (const { key } of layoutFields) gridForm.elements.namedItem(key).value = layout[key];
        gridForm.elements.deskColor.value = layout.deskColor;
        gridForm.elements.deskDragMode.value = layout.deskDragMode;
      }

      function syncSeatOptions() {
        seatCount.textContent = placements.length;
        seatForm.elements.seatIndex.replaceChildren(...placements.map(({ rowIndex, columnIndex }, index) => {
          const option = document.createElement('option');
          option.value = index;
          option.textContent = `${index + 1} 号座位（${rowIndex + 1} 行 ${columnIndex + 1} 列）`;
          return option;
        }));
      }
      syncSeatOptions();

      function selectSeat(index) {
        selectedSeat = index;
        const { x, z, kind, color } = placements[index].seat;
        const fields = seatForm.elements;
        fields.seatIndex.value = index;
        fields.x.value = x;
        fields.z.value = z;
        fields.kind.value = kind;
        fields.color.value = color;
        furniture[index].seatGroup.add(selectedRing);
      }

      function applyLayout(next, message, { robot = currentRobot(), fitCapacity = false, cloudRequestId } = {}) {
        const nextPlacements = furniturePositions(next);
        const nextRoom = classroomGeometry(next);
        const error = layoutError(next, nextPlacements, nextRoom, robot);
        if (error) {
          if (fitCapacity) {
            const fitted = fitSeating(next, robot);
            if (fitted) {
              const adjustments = [];
              if (fitted.roomWidth !== next.roomWidth || fitted.roomDepth !== next.roomDepth) adjustments.push('教室尺寸');
              if (fitted.rows[0].z !== next.rows[0].z) adjustments.push('桌椅位置');
              return applyLayout(fitted, `${message}已自动调整${adjustments.join('和')}。`, { robot });
            }
          }
          report(error);
          return false;
        }
        const resized = next.roomWidth !== layout.roomWidth || next.roomDepth !== layout.roomDepth;
        const gridChanged = next.rows.length !== layout.rows.length || next.columns.length !== layout.columns.length;
        const { rowIndex, columnIndex } = placements[selectedSeat];
        layout = next;
        placements = nextPlacements;
        room = nextRoom;
        if (gridChanged) {
          syncFurniture();
          syncSeatOptions();
          selectedSeat = Math.min(rowIndex, layout.rows.length - 1) * layout.columns.length +
            Math.min(columnIndex, layout.columns.length - 1);
        }
        renderLayout();
        if (resized) {
          renderRoom(room);
          frameOverview(!layoutPanel.hidden);
        } else {
          positionPodium(room.podium);
        }
        selectSeat(selectedSeat);
        report(message);
        onLayoutChange?.(layout, undefined, cloudRequestId);
        return true;
      }

      function applyCloudLayout(savedLayout, cloudRequestId) {
        if (!layoutPanel.hidden || calibration) return { ok: false, error: '请先完成当前布置或校准，再加载云布局。' };
        stopInput();
        const next = restoreLayout(savedLayout);
        if (!next) return { ok: false, error: '云端布局内容、教室尺寸或座位安排无效，当前教室保持不变。' };
        const robot = next.initialPose || classroomStart;
        if (!applyLayout(next, '', { robot, cloudRequestId })) {
          return { ok: false, error: layoutMessage || '云端布局与当前教室或机器人位置冲突，当前教室保持不变。' };
        }
        if (next.initialPose) resetRobot(next.initialPose);
        else resetRobot(startPosition(classroomStart));
        saveFailed = false;
        report('已加载云布局。');
        return { ok: true };
      }

      function layoutWithSeat(index, changes) {
        const { rowIndex, columnIndex } = placements[index];
        const seats = layout.seats.slice();
        const row = seats[rowIndex].slice();
        row[columnIndex] = { ...row[columnIndex], ...changes };
        seats[rowIndex] = row;
        return { ...layout, seats };
      }

      function aimRay(event) {
        const rect = canvas.getBoundingClientRect();
        pointer.x = ((event.clientX - rect.left) / rect.width) * 2 - 1;
        pointer.y = -((event.clientY - rect.top) / rect.height) * 2 + 1;
        activeCamera.updateMatrixWorld();
        raycaster.setFromCamera(pointer, activeCamera);
      }

      function furnitureAtPointer() {
        scene.updateMatrixWorld(true);
        for (const { object } of raycaster.intersectObjects(scene.children, true)) {
          if (!object.isMesh || object.material.transparent) continue;
          let node = object;
          let picked;
          while (node && node.visible) {
            picked ??= node.userData.furniture;
            node = node.parent;
          }
          if (!node) return picked;
        }
      }

      function robotAtPointer() {
        bumi.updateWorldMatrix(true, true);
        for (const { object } of raycaster.intersectObject(bumi, true)) {
          if (!object.isMesh || object.material.transparent) continue;
          let visible = true;
          for (let node = object; node && node !== bumi; node = node.parent) {
            if (!node.visible) visible = false;
          }
          if (visible) return true;
        }
        return false;
      }

      function startRobotDrag(event) {
        if (camMode === 'first-person') return;
        aimRay(event);
        if (!robotAtPointer()) return;
        const point = raycaster.ray.intersectPlane(ground, groundHit);
        if (!point) return;
        stopInput();
        if (state.pose) startPose('');
        robotDrag = {
          pointerId: event.pointerId,
          offsetX: state.rx - point.x, offsetZ: state.rz - point.z,
          lastX: state.rx, lastZ: state.rz,
        };
        downPt = null;
        if (controls) controls.enabled = false;
        stageEl.classList.add('classroom-bumi-dragging');
        canvas.setPointerCapture(event.pointerId);
        event.preventDefault();
        event.stopImmediatePropagation();
      }

      function previewRobotDrag(event) {
        aimRay(event);
        const point = raycaster.ray.intersectPlane(ground, groundHit);
        if (!point) return;
        const { offsetX, offsetZ, lastX, lastZ } = robotDrag;
        const x = point.x + offsetX, z = point.z + offsetZ;
        if (!blocked(x, z)) {
          const dx = x - lastX, dz = z - lastZ;
          const distance = Math.hypot(dx, dz);
          if (distance > 1e-5) {
            // Bumi's face and toes point along local +Z, so yaw follows (dx, dz).
            dragTargetYaw = Math.atan2(dx, dz);
          }
          state.rx = x;
          state.rz = z;
          robotDrag.lastX = x;
          robotDrag.lastZ = z;
          state.resetMotion = true;
        }
      }

      finishRobotDrag = () => {
        if (!robotDrag) return;
        const { pointerId } = robotDrag;
        robotDrag = null;
        if (canvas.hasPointerCapture(pointerId)) canvas.releasePointerCapture(pointerId);
        stageEl.classList.remove('classroom-bumi-dragging');
        if (controls) controls.enabled = camMode !== 'first-person';
      };
      cancelRobotDrag = () => {
        finishRobotDrag();
        dragTargetYaw = null;
        downPt = null;
      };

      function showGroupMarkers(positions, group, groupIndex) {
        const key = group === 'rows' ? 'rowIndex' : 'columnIndex';
        const members = positions.filter(position => position[key] === groupIndex);
        groupMarkers.forEach((marker, index) => {
          marker.visible = index < members.length;
          if (!marker.visible) return;
          const { desk } = members[index];
          marker.position.set(desk.x, 0.017, desk.z - desk.halfZ - 0.08);
        });
      }

      function layoutWithRoomSize(field, value) {
        const size = Math.max(field.min, Math.min(field.max, Math.round(value * 100) / 100));
        return { ...layout, [field.key]: size };
      }

      function previewDrag(event) {
        aimRay(event);
        const point = raycaster.ray.intersectPlane(ground, groundHit);
        const { kind, index, group, groupIndex, edge, originX, originZ } = drag;
        drag.preview = null;
        if (!point) {
          report('请将指针拖向教室地面。');
          return;
        }
        const dx = point.x - originX;
        const dz = point.z - originZ;
        let next;
        if (edge) {
          const delta = edge.axis === 'x' ? dx : dz;
          next = layoutWithRoomSize(edge.field, layout[edge.field.key] + 2 * edge.direction * delta);
        } else if (kind === 'podium') {
          const { x, z } = room.podium;
          const position = { x: rounded(x + dx), z: rounded(z + dz) };
          if (position.x === rounded(x) && position.z === rounded(z)) {
            positionPodium(room.podium);
            report('');
            return;
          }
          next = { ...layout, podium: position };
        } else if (group) {
          const offsets = layout[group].slice();
          const { x, z } = offsets[groupIndex];
          offsets[groupIndex] = { x: rounded(x + dx), z: rounded(z + dz) };
          next = { ...layout, [group]: offsets };
        } else {
          const { rowIndex, columnIndex } = placements[index];
          const seat = layout.seats[rowIndex][columnIndex];
          next = layoutWithSeat(index, { dx: rounded(seat.dx + dx), dz: rounded(seat.dz + dz) });
        }
        const preview = furniturePositions(next);
        const previewRoom = edge || kind === 'podium' ? classroomGeometry(next) : room;
        const error = layoutError(next, preview, previewRoom, currentRobot());
        if (!error) {
          drag.preview = next;
          if (edge) {
            renderRoom(previewRoom);
            gridForm.elements.namedItem(edge.field.key).value = next[edge.field.key];
          } else if (kind === 'podium') {
            positionPodium(previewRoom.podium);
          } else {
            positionFurniture(preview);
            if (group) showGroupMarkers(preview, group, groupIndex);
          }
        }
        report(error);
      }

      function finishDrag(commit = false) {
        if (!drag) return;
        const { kind, index, group, groupIndex, edge, pointerId, preview } = drag;
        drag = null;
        if (canvas.hasPointerCapture(pointerId)) canvas.releasePointerCapture(pointerId);
        stageEl.classList.remove('classroom-furniture-dragging');
        groupMarkers.forEach(marker => { marker.visible = false; });
        selectedRing.visible = !layoutPanel.hidden;
        if (controls) controls.enabled = true;
        let message;
        if (edge) message = '教室尺寸已更新。';
        else if (kind === 'podium') message = '讲台已移动。';
        else if (group) message = `第 ${groupIndex + 1} ${group === 'rows' ? '行' : '列'}桌椅已移动。`;
        else message = `${index + 1} 号座位已更新。`;
        if (commit && preview && applyLayout(preview, message)) {
          if (group === 'rows') syncRowSpacing();
          return;
        }
        if (edge) {
          renderRoom(room);
          gridForm.elements.namedItem(edge.field.key).value = layout[edge.field.key];
        } else if (kind === 'podium') {
          positionPodium(room.podium);
        } else positionFurniture(placements);
        if (!commit) report('已取消拖动。');
      }

      function finishNumberDrag(cancel = false) {
        if (!numberDrag) return;
        const { grip, input, pointerId, originalValue } = numberDrag;
        numberDrag = null;
        grip.classList.remove('is-dragging');
        if (grip.hasPointerCapture(pointerId)) grip.releasePointerCapture(pointerId);
        if (cancel) input.value = originalValue;
      }

      for (const field of [...roomFields, ...capacityFields]) {
        const { key, min, max, step = 0.01, dragStep = step === 1 ? 1 : 0.05 } = field;
        const input = gridForm.elements.namedItem(key);
        const grip = gridForm.querySelector(`[data-numeric-grip="${key}"]`);
        const maxTicks = Math.round((max - min) / step);
        const ticksPerDragStep = Math.round(dragStep / step);

        function setDraggedValue(ticks) {
          const nextTicks = Math.max(0, Math.min(maxTicks, numberDrag.startTicks + ticks));
          const value = String(rounded(min + nextTicks * step));
          if (input.value !== value) {
            input.value = value;
            report('');
          }
        }

        function moveNumber(event) {
          if (numberDrag?.pointerId !== event.pointerId) return;
          const deltaY = numberDrag.startY - event.clientY;
          numberDrag.moved ||= Math.hypot(event.clientX - numberDrag.startX, deltaY) >= 4;
          if (!numberDrag.moved) return;
          const steps = Math.trunc(deltaY / 8);
          if (steps) setDraggedValue(steps * ticksPerDragStep);
          else input.value = numberDrag.originalValue;
        }

        grip.addEventListener('pointerdown', event => {
          if (event.button !== 0 || !event.isPrimary || numberDrag || drag) return;
          const applied = key === 'rowCount' ? layout.rows.length
            : key === 'columnCount' ? layout.columns.length : layout[key];
          const startValue = Number.isFinite(input.valueAsNumber) ? input.valueAsNumber : applied;
          const startTicks = Math.max(0, Math.min(maxTicks, Math.round((startValue - min) / step)));
          numberDrag = {
            grip, input, pointerId: event.pointerId, originalValue: input.value,
            startX: event.clientX, startY: event.clientY, startTicks, moved: false
          };
          grip.classList.add('is-dragging');
          grip.setPointerCapture(event.pointerId);
          event.preventDefault();
        });
        grip.addEventListener('pointermove', moveNumber);
        grip.addEventListener('pointerup', event => {
          if (numberDrag?.pointerId !== event.pointerId) return;
          moveNumber(event);
          if (!numberDrag.moved) {
            const { top, height } = grip.getBoundingClientRect();
            setDraggedValue(event.clientY < top + height / 2 ? 1 : -1);
          }
          finishNumberDrag();
        });
        const cancelNumber = event => {
          if (numberDrag?.pointerId === event.pointerId) finishNumberDrag(true);
        };
        grip.addEventListener('pointercancel', cancelNumber);
        grip.addEventListener('lostpointercapture', cancelNumber);
      }

      function setEditing(editing) {
        cancelDrag();
        downPt = null;
        stopInput();
        if (!actions.hidden) showActions(false);
        if (editing) {
          if (camMode !== 'overview') cameraButtons[0].click();
          syncGridForm();
          selectSeat(selectedSeat);
        }
        layoutPanel.hidden = !editing;
        onEditingChange?.(editing);
        calibrationToggle.disabled = editing;
        if (editing) layoutScroll.scrollTop = 0;
        resizeHandles.hidden = !editing;
        frameOverview(editing);
        resize();
        layoutToggle.setAttribute('aria-pressed', String(editing));
        layoutToggle.textContent = editing ? '完成布置' : '布置教室';
        stageEl.classList.toggle('classroom-layout-editing', editing);
        cameraButtons.forEach(button => { button.disabled = editing; });
        selectedRing.visible = editing;
        if (!editing) layoutToggle.focus({ preventScroll: true });
        report('');
      }

      function bindLayoutForm(form, apply) {
        // The classroom iframe allows scripts only. Apply in the scene without submitting the form.
        const button = form.querySelector('button');
        form.addEventListener('input', () => report(''));
        button.addEventListener('click', () => {
          const details = form.querySelector(':invalid')?.closest('details');
          if (details) details.open = true;
          if (!form.reportValidity()) return;
          finishNumberDrag();
          finishDrag();
          apply();
        });
        form.addEventListener('keydown', event => {
          if (event.key === 'Enter' && event.target.matches('input[type="number"]')) {
            event.preventDefault();
            button.click();
          }
        });
      }

      layoutToggle.disabled = false;
      layoutToggle.addEventListener('click', () => setEditing(layoutPanel.hidden));
      gridForm.elements.deskDragMode.addEventListener('change', event => {
        layout = { ...layout, deskDragMode: event.target.value };
        onLayoutChange?.(layout);
      });
      bindLayoutForm(gridForm, () => {
        const fields = gridForm.elements;
        const rowCount = fields.rowCount.valueAsNumber;
        const columnCount = fields.columnCount.valueAsNumber;
        const spacing = fields.rowSpacing.valueAsNumber;
        const next = {
          ...resizeSeating(layout, rowCount, columnCount, spacing),
          deskColor: fields.deskColor.value
        };
        for (const { key } of layoutFields) next[key] = fields.namedItem(key).valueAsNumber;
        const countChanged = rowCount !== layout.rows.length || columnCount !== layout.columns.length;
        const roomEdited = roomFields.some(({ key }) => key === 'rowSpacing'
          ? Number.isFinite(spacing) && spacing !== uniformRowSpacing(layout)
          : next[key] !== layout[key]);
        const capacity = rowCount * columnCount;
        const adjusted = next.studentCount > capacity;
        next.studentCount = Math.min(next.studentCount, capacity);
        const message = `教室布局已更新，共 ${capacity} 套桌椅。${adjusted ? `学生人数已调整为 ${capacity} 人。` : ''}`;
        if (applyLayout(next, message, { fitCapacity: countChanged && !roomEdited })) syncGridForm();
      });
      seatForm.elements.seatIndex.addEventListener('change', event => {
        finishDrag();
        selectSeat(Number(event.target.value));
        report('');
      });
      bindLayoutForm(seatForm, () => {
        const { x, z, kind, color } = seatForm.elements;
        const { desk } = placements[selectedSeat];
        const next = layoutWithSeat(selectedSeat, {
          dx: rounded(x.valueAsNumber - desk.x), dz: rounded(z.valueAsNumber - desk.z),
          kind: kind.value, color: color.value
        });
        applyLayout(next, `${selectedSeat + 1} 号座位已更新。`);
      });
      container.querySelector('#classroom-layout-reset').addEventListener('click', () => {
        cancelDrag();
        const next = defaultLayout();
        if (layout.initialPose) next.initialPose = layout.initialPose;
        if (applyLayout(next, '已恢复默认布局。', { robot: startPosition() })) {
          resetRobot(startPosition());
          syncGridForm();
        }
      });

      function startDrag(event, details) {
        drag = {
          ...details, pointerId: event.pointerId, originX: groundHit.x, originZ: groundHit.z, preview: null
        };
        report('');
        if (controls) controls.enabled = false;
        stageEl.classList.add('classroom-furniture-dragging');
        canvas.setPointerCapture(event.pointerId);
        event.preventDefault();
        event.stopImmediatePropagation();
      }

      edgeButtons.forEach(button => {
        const edge = roomEdges[button.dataset.roomEdge];
        button.addEventListener('pointerdown', event => {
          if (event.button !== 0 || !event.isPrimary || drag || numberDrag) return;
          aimRay(event);
          if (raycaster.ray.intersectPlane(ground, groundHit)) startDrag(event, { edge });
        });
        button.addEventListener('keydown', event => {
          const keys = edge.axis === 'x' ? ['ArrowLeft', 'ArrowRight'] : ['ArrowUp', 'ArrowDown'];
          const keyIndex = keys.indexOf(event.key);
          if (keyIndex === -1 || drag || numberDrag) return;
          event.preventDefault();
          const { field, direction } = edge;
          const next = layoutWithRoomSize(field, layout[field.key] + (keyIndex === 0 ? -0.1 : 0.1) * direction);
          if (applyLayout(next, '教室尺寸已更新。')) gridForm.elements.namedItem(field.key).value = layout[field.key];
        });
      });

      canvas.addEventListener('pointerdown', e => {
        if (e.button !== 0 || !e.isPrimary) return;
        if (!layoutPanel.hidden) {
          if (drag || robotDrag || numberDrag) return;
          aimRay(e);
          const picked = furnitureAtPointer();
          if (!picked || !raycaster.ray.intersectPlane(ground, groundHit)) return;
          const { index, kind } = picked;
          if (kind === 'podium') {
            startDrag(e, picked);
            return;
          }
          const group = kind === 'desk' ? layout.deskDragMode : null;
          const { rowIndex, columnIndex } = placements[index];
          const groupIndex = group === 'rows' ? rowIndex : columnIndex;
          selectSeat(index);
          if (group) {
            selectedRing.visible = false;
            showGroupMarkers(placements, group, groupIndex);
          }
          startDrag(e, { index, group, groupIndex });
          return;
        }
        if (robotDrag) {
          downPt = null;
          return;
        }
        if (!actions.hidden) {
          showActions(false);
          downPt = null;
          return;
        }
        if (inSandbox && sandbox.pick(e, bumi)) return;
        if (e.pointerType === 'mouse' || e.pointerType === 'touch') startRobotDrag(e);
        if (robotDrag) return;
        downPt = { x: e.clientX, y: e.clientY, id: e.pointerId };
      }, true);
      canvas.addEventListener('pointermove', e => {
        if (robotDrag?.pointerId === e.pointerId) {
          previewRobotDrag(e);
          e.preventDefault();
        } else if (drag?.pointerId === e.pointerId) previewDrag(e);
      });
      canvas.addEventListener('pointerup', e => {
        if (robotDrag?.pointerId === e.pointerId) {
          previewRobotDrag(e);
          finishRobotDrag();
          return;
        }
        if (drag?.pointerId === e.pointerId) {
          previewDrag(e);
          finishDrag(true);
          return;
        }
        if (downPt?.id !== e.pointerId) return;
        const { x, y } = downPt;
        downPt = null;
        if (Math.hypot(e.clientX - x, e.clientY - y) > 6) return;
        aimRay(e);
        const hits = raycaster.intersectObject(inSandbox ? sandbox.floor : floor);
        if (hits.length) {
          const { x: hitX, z: hitZ } = hits[0].point;
          if (!calibrationPanel.hidden) {
            previewPose({ x: hitX, z: hitZ, yaw: currentPose().yaw });
            return;
          }
          stopInput();
          const { left, right, front, rear } = inSandbox ? sandbox.bounds : room.bounds;
          const pad = robotClearance + 0.02;
          state.targetX = T.MathUtils.clamp(hitX, left + pad, right - pad);
          state.targetZ = T.MathUtils.clamp(hitZ, front + pad, rear - pad);
          flashRemote();
        }
      });
      const cancelPointer = e => {
        if (robotDrag?.pointerId === e.pointerId) cancelRobotDrag();
        if (drag?.pointerId === e.pointerId) finishDrag();
        if (downPt?.id === e.pointerId) downPt = null;
      };
      canvas.addEventListener('pointercancel', cancelPointer);
      canvas.addEventListener('lostpointercapture', cancelPointer);
      function cancelDrag() {
        sandbox?.cancel();
        cancelRobotDrag();
        finishDrag();
        finishNumberDrag(true);
      }
      window.addEventListener('blur', cancelDrag);

      function startPosition(fallback = state.mode === 'math' ? mathStart : classroomStart) {
        if (inSandbox) return sandbox.start;
        const pose = layout.initialPose;
        if (pose && !blocked(pose.x, pose.z)) return pose;
        return blocked(fallback.x, fallback.z) ? classroomStart : fallback;
      }

      const calibrationStatus = container.querySelector('#classroom-calibration-status');
      const cameraButton = container.querySelector('#classroom-calibration-camera');
      const saveButton = container.querySelector('#classroom-calibration-save');
      const cancelButton = container.querySelector('#classroom-calibration-cancel');
      const stepButtons = calibrationPanel.querySelectorAll('[data-calibration-step]');
      let calibration = null;
      let previousCommandPose = null;
      let driveBlocked = false;
      let driveGait = null;
      let driveGaitAt = 0;
      let nextRequestId = 0;
      const currentPose = () => ({
        ...currentRobot(), yaw: Math.atan2(Math.sin(state.ry), Math.cos(state.ry))
      });

      function previewPose(pose) {
        if (!calibration || calibration.syncId || calibration.saving || calibration.camera) return;
        if (!validPose(pose) || blocked(pose.x, pose.z)) {
          calibrationStatus.textContent = '此位置无法站立，请选择教室内的空地。';
          return;
        }
        resetRobot(pose);
        calibrationStatus.textContent = `预览位置 X ${pose.x.toFixed(2)}，Z ${pose.z.toFixed(2)}。对齐后即可保存。`;
      }

      function endCalibration(saved, error) {
        if (!calibration) return;
        if (calibration.camera) onCameraCancel?.(calibration.camera);
        if (!saved) resetRobot(calibration.original);
        const camera = calibration.view;
        const { syncId } = calibration;
        calibration = null;
        previousCommandPose = null;
        driveGait = null;
        driveBlocked = false;
        calibrationPanel.hidden = true;
        calibrationToggle.setAttribute('aria-expanded', 'false');
        stageEl.classList.remove('classroom-calibrating');
        layoutToggle.disabled = false;
        cameraButtons.forEach(button => { button.disabled = false; });
        container.querySelector(`[data-sim-cam="${camera}"]`).click();
        resize();
        calibrationToggle.focus({ preventScroll: true });
        onCalibrationChange?.(false, saved, syncId, error);
      }

      function updateCalibrationControls() {
        const busy = Boolean(calibration.camera || calibration.saving);
        cameraButton.disabled = busy;
        saveButton.disabled = busy;
        cancelButton.disabled = Boolean(calibration.saving);
        stepButtons.forEach(button => { button.disabled = busy; });
      }

      calibrationToggle.disabled = false;
      function beginCalibration(syncId) {
        if (inSandbox || calibration || !layoutPanel.hidden) return;
        finishRobotDrag();
        downPt = null;
        if (!actions.hidden) showActions(false);
        stopInput();
        calibration = { original: currentPose(), view: camMode, camera: null, saving: null, syncId };
        resetRobot(calibration.original);
        cameraButtons[0].click();
        calibrationPanel.hidden = false;
        calibrationToggle.setAttribute('aria-expanded', 'true');
        stageEl.classList.add('classroom-calibrating');
        layoutToggle.disabled = true;
        cameraButtons.forEach(button => { button.disabled = true; });
        updateCalibrationControls();
        frameOverview(true);
        resize();
        calibrationPanel.classList.toggle('syncing', Boolean(syncId));
        calibrationPanel.querySelector('h2').textContent = syncId ? '同步 Bumi' : '初始位置校准';
        calibrationStatus.textContent = syncId ? '请保持真机静止，正在定位。' : '';
        (syncId ? cancelButton : cameraButton).focus({ preventScroll: true });
        onCalibrationChange?.(true, false, syncId);
        return { roomWidth: layout.roomWidth, roomDepth: layout.roomDepth, before: calibration.original };
      }
      calibrationToggle.addEventListener('click', () => {
        if (!calibration) beginCalibration();
        else if (!calibration.saving) endCalibration(false);
      });
      cancelButton.addEventListener('click', () => endCalibration(false));
      const increments = {
        front: [0, -0.1, 0], back: [0, 0.1, 0], left: [-0.1, 0, 0], right: [0.1, 0, 0],
        'turn-left': [0, 0, Math.PI / 36], 'turn-right': [0, 0, -Math.PI / 36]
      };
      stepButtons.forEach(button => button.addEventListener('click', () => {
        const [dx, dz, dyaw] = increments[button.dataset.calibrationStep];
        const angle = state.ry + dyaw;
        previewPose({ x: rounded(state.rx + dx), z: rounded(state.rz + dz), yaw: Math.atan2(Math.sin(angle), Math.cos(angle)) });
      }));
      cameraButton.addEventListener('click', () => {
        calibration.camera = ++nextRequestId;
        updateCalibrationControls();
        onCameraRequest?.({ requestId: calibration.camera, roomWidth: layout.roomWidth, roomDepth: layout.roomDepth });
      });
      function saveInitialPose(pose) {
        calibration.saving = ++nextRequestId;
        calibration.submitted = pose;
        updateCalibrationControls();
        const { twinBaseline, ...currentLayout } = layout;
        calibration.submittedLayout = { ...currentLayout, initialPose: calibration.submitted,
          ...(calibration.twinBaseline && { twinBaseline: calibration.twinBaseline }) };
        onLayoutChange?.(calibration.submittedLayout, calibration.saving);
      }
      saveButton.addEventListener('click', () => saveInitialPose(currentPose()));

      function applySync(id, pose, baseline) {
        if (!calibration || calibration.syncId !== id || calibration.saving) return;
        if (!validPose(pose) || blocked(pose.x, pose.z)) {
          endCalibration(false, '同步后的位置超出可站立区域或与家具重叠。请检查参照区、基准和教室布置。');
          return;
        }
        calibration.twinBaseline = baseline;
        saveInitialPose({ x: pose.x, z: pose.z, yaw: pose.yaw });
      }

      function cameraResult({ requestId, pose, error }) {
        if (!calibration?.camera || calibration.camera !== requestId) return;
        calibration.camera = null;
        updateCalibrationControls();
        if (pose) previewPose(pose);
        else calibrationStatus.textContent = error || '已取消拍摄，可继续手动校准。';
      }

      function followCommandPose(pose) {
        const previous = previousCommandPose;
        const elapsed = (performance.now() - driveGaitAt) / 1000;
        previousCommandPose = pose || null;
        driveGait = null;
        driveGaitAt = performance.now();
        if (!pose || !previous || previous.epoch !== pose.epoch) {
          driveBlocked = false;
          return;
        }
        if (calibration || !layoutPanel.hidden || robotDrag) return;
        const dx = pose.x - previous.x, dz = pose.z - previous.z;
        const turn = pose.yaw - previous.yaw;
        if (![dx, dz, turn, state.ry + turn].every(Number.isFinite)) { driveBlocked = true; return; }
        if (!dx && !dz && !turn) return;
        dragTargetYaw = null;
        if (held.size || direction || pulse || remoteMotion || pendingTurn ||
            forwardSpeed || sideSpeed || turnSpeed || state.targetX !== null) stopInput();
        if (state.pose) startPose('');
        // Rotate the connection-relative displacement into the classroom's
        // calibrated coordinate system. Yaw deltas retain their signed angle.
        const offset = state.ry - previous.yaw;
        const x = Math.cos(offset) * dx + Math.sin(offset) * dz;
        const z = -Math.sin(offset) * dx + Math.cos(offset) * dz;
        const heading = state.ry + turn / 2;
        state.ry += turn;
        const length = Math.hypot(x, z);
        if (!Number.isFinite(length) || length > (inSandbox ? Math.hypot(16, 16) : Math.hypot(layout.roomWidth, layout.roomDepth))) {
          driveBlocked = true;
          return;
        }
        const slices = Math.max(1, Math.ceil(length / robotClearance));
        driveBlocked = false;
        for (let i = 0; i < slices; i++) {
          const nx = state.rx + x / slices, nz = state.rz + z / slices;
          if (blocked(nx, nz)) { driveBlocked = true; break; }
          state.rx = nx;
          state.rz = nz;
        }
        if (pose.moving && !driveBlocked && elapsed >= 0.01 && elapsed <= 0.5) {
          driveGait = {
            forward: (x * Math.sin(heading) + z * Math.cos(heading)) / elapsed,
            side: (x * Math.cos(heading) - z * Math.sin(heading)) / elapsed,
            turn: turn / elapsed,
          };
          footstepsActive = true;
        }
      }

      syncSceneMode = () => {
        cancelDrag();
        resetRobot(startPosition());
        if (!actions.hidden) showActions(false);
        furniture.forEach(({ landmark, scroll }) => {
          if (landmark) landmark.visible = state.mode === 'english';
          scroll.visible = state.mode === 'chinese';
        });
        spareMask.visible = state.mode === 'chinese';
        mathProps.visible = state.mode === 'math';
        maskAlien.visible = state.mode === 'english';
        maskLibai.visible = state.mode === 'chinese';
        maskMath.visible = state.mode === 'math';
        mathRing.visible = state.mode === 'math';
      };
      syncSceneMode();

      function blocked(nx, nz) {
        if (inSandbox) return sandbox.blocked(nx, nz);
        const obstacle = robotObstacle({ x: nx, z: nz }, placements, room);
        if (obstacle) return obstacle;
        if (state.mode === 'math') {
          for (const c of mathCones) {
            if (Math.hypot(nx - c.x, nz - c.z) < mathConeClearance) return 'cone';
          }
        }
        return '';
      }

      const resize = () => {
        const w = stageEl.clientWidth || 800;
        const h = stageEl.clientHeight || Math.round(w * 9 / 16);
        renderer.setSize(w, h, false);
        camera.aspect = w / h;
        // Fit the floor horizontally when the configuration panel shares the window.
        camera.fov = layoutPanel.hidden && calibrationPanel.hidden ? 40 : Math.max(40, T.MathUtils.radToDeg(2 * Math.atan(0.6 / camera.aspect)));
        camera.updateProjectionMatrix();
        firstPersonCamera.aspect = w / h;
        firstPersonCamera.updateProjectionMatrix();
      };
      resize();
      const ro = 'ResizeObserver' in window ? new ResizeObserver(resize) : null;
      ro?.observe(stageEl);

      function frameOverview(editing) {
        const scale = inSandbox ? 1.18 : room.viewScale;
        camera.position.set(0, (editing ? 8.2 : 5.2) * scale, (editing ? 7.8 : 6.9) * scale);
        if (controls) {
          controls.maxDistance = 12.5 * Math.max(1, scale);
          controls.target.set(0, editing ? 0 : 0.85, -0.3);
          controls.update();
        }
      }
      frameOverview(false);

      function changeScene(next, reset) {
        if (calibration || !layoutPanel.hidden || !['classroom', 'sandbox'].includes(next)) return false;
        const useSandbox = next === 'sandbox';
        if (useSandbox && !sandbox) {
          sandbox = window.createBumiSandbox({
            T, canvas, container, addBox, addSph, makeChild, robot: currentPose,
            clearance: robotClearance, raycaster, aimRay, ground, stopInput,
            allowDrag: () => inSandbox && !robotDrag && actions.hidden,
            setDragging(active) {
              downPt = null;
              if (controls) controls.enabled = !active && camMode !== 'first-person';
            }
          });
        }
        cancelDrag();
        showActions(false);
        stopAction();
        followCommandPose(null);
        if (inSandbox !== useSandbox) {
          if (inSandbox) sandboxPose = currentPose();
          else classroomPose = currentPose();
          inSandbox = useSandbox;
          (inSandbox ? sandbox.scene : scene).add(bumi, clickRing);
          layoutToggle.hidden = calibrationToggle.hidden = inSandbox;
          container.querySelector('.sim3d-tools').hidden = inSandbox;
          stageEl.setAttribute('aria-label', inSandbox ? '3D 沙盒互动仿真画面' : '3D 教室互动仿真画面');
          resize();
        }
        sandbox?.setActive(inSandbox);
        const saved = inSandbox ? sandboxPose : classroomPose;
        resetRobot(reset ? startPosition() : saved || startPosition());
        if (camMode === 'overview') frameOverview(false);
        return true;
      }

      let prevTime = performance.now();
      let movementHit = '';
      let rafId = 0;
      let paused = false;
      const actionAnchor = new T.Vector3();
      const edgeAnchor = new T.Vector3();

      function positionRoomHandles() {
        if (resizeHandles.hidden) return;
        const { halfWidth, halfDepth } = displayedRoom;
        const w = stageEl.clientWidth;
        const h = stageEl.clientHeight;
        camera.updateMatrixWorld();
        for (const button of edgeButtons) {
          const edge = roomEdges[button.dataset.roomEdge];
          if (edge.axis === 'x') edgeAnchor.set(edge.direction * (halfWidth - 0.22), 0, 0.7);
          else edgeAnchor.set(0, 0, halfDepth - 0.18);
          edgeAnchor.project(camera);
          button.style.left = `${T.MathUtils.clamp((1 + edgeAnchor.x) * w / 2, 18, w - 18)}px`;
          button.style.top = `${T.MathUtils.clamp((1 - edgeAnchor.y) * h / 2, 18, h - 18)}px`;
        }
      }

      function positionActions() {
        if (actions.hidden) return;
        const w = stageEl.clientWidth;
        if (activeCamera === firstPersonCamera) {
          actions.style.left = `${Math.max(6, (w - actions.offsetWidth) / 2)}px`;
          actions.style.top = '6px';
          return;
        }
        camera.updateMatrixWorld();
        actionAnchor.copy(bumi.position).y += 1.14;
        actionAnchor.project(camera);
        const h = stageEl.clientHeight;
        const x = (actionAnchor.x + 1) * w / 2 - actions.offsetWidth / 2;
        const y = (1 - actionAnchor.y) * h / 2 - actions.offsetHeight - 8;
        actions.style.left = `${Math.max(6, Math.min(w - actions.offsetWidth - 6, x))}px`;
        actions.style.top = `${Math.max(6, Math.min(h - actions.offsetHeight - 6, y))}px`;
      }

      function animate(now) {
        if (paused) return;
        const dt = Math.min(0.10, Math.max(0, (now - prevTime) * 0.001));
        prevTime = now;
        const sec = now * 0.001;

        if (dragTargetYaw !== null) {
          const angle = dragTargetYaw - state.ry;
          const remaining = Math.atan2(Math.sin(angle), Math.cos(angle));
          // Limit visible turn steps even when a frame arrives late.
          const maxTurn = dragTurnSpeed * Math.min(dt, 0.033);
          const step = T.MathUtils.clamp(remaining, -maxTurn, maxTurn);
          state.ry += step;
          if (step !== 0) state.resetMotion = true;
          if (step === remaining) dragTargetYaw = null;
        }

        const command = { forward: 0, side: 0, turn: 0 };
        if (remoteMotion) command[remoteMotion[0]] = remoteMotion[1];
        else if (pulse) command[pulse.axis] = pulse.speed;
        else if (direction && !pendingTurn) {
          if (isTurn(direction)) command.turn = turnSign(direction) * bumiTurnSpeed;
          else command.forward = strideSpeed(direction);
        }
        const navigating = !remoteMotion && state.targetX !== null && state.targetZ !== null;
        if (navigating) {
          clickRing.position.set(state.targetX, 0.012, state.targetZ);
          clickRing.material.opacity = 0.7;
          const dx = state.targetX - state.rx;
          const dz = state.targetZ - state.rz;
          const dist = Math.hypot(dx, dz);
          if (dist < 0.12) {
            state.targetX = state.targetZ = null;
          } else {
            const desiredYaw = Math.atan2(dx, dz);
            const angle = desiredYaw - state.ry;
            const diff = Math.atan2(Math.sin(angle), Math.cos(angle));
            if (Math.abs(diff) > 0.18) command.turn = Math.sign(diff) * bumiTurnSpeed;
            else command.forward = bumiForwardSpeed;
          }
        } else {
          clickRing.material.opacity = 0;
        }

        let travel, sideTravel, yawChange;
        if (navigating) {
          forwardSpeed = command.forward;
          sideSpeed = 0;
          turnSpeed = command.turn;
          travel = forwardSpeed * dt;
          sideTravel = 0;
          yawChange = turnSpeed * dt;
        } else {
          const commandTime = Math.min(dt, pulse?.remaining ?? dt);
          const strideLimit = (command.forward || forwardSpeed) < 0 ? bumiBackwardSpeed : bumiForwardSpeed;
          const forward = rampSpeed(forwardSpeed, command.forward, dt, strideLimit, driveStartTime, driveStopTime, commandTime);
          const side = rampSpeed(sideSpeed, command.side, dt, bumiSideSpeed, driveStartTime, driveStopTime, commandTime);
          const turn = rampSpeed(turnSpeed, command.turn, dt, bumiTurnSpeed, turnStartTime, turnStopTime, commandTime);
          forwardSpeed = forward.next;
          sideSpeed = side.next;
          turnSpeed = turn.next;
          travel = forward.travel;
          sideTravel = side.travel;
          yawChange = turn.travel;
        }
        const middleYaw = state.ry + yawChange / 2;
        state.ry += yawChange;
        let hit = '';
        if (travel || sideTravel) {
          const sine = Math.sin(middleYaw), cosine = Math.cos(middleYaw);
          const nx = state.rx + sine * travel + cosine * sideTravel;
          const nz = state.rz + cosine * travel - sine * sideTravel;
          hit = blocked(nx, nz);
          if (!hit) {
            state.rx = nx;
            state.rz = nz;
          } else {
            state.targetX = state.targetZ = null;
            forwardSpeed = sideSpeed = command.forward = command.side = 0;
            if (hit !== movementHit) {
              stopFootsteps();
              if (hit === 'cone' || hit === 'furniture') startPose('tilt');
            }
          }
        }
        if (!hit && (travel || sideTravel || yawChange)) footstepsActive = true;
        movementHit = hit;

        bumi.position.set(state.rx, 0, state.rz);
        bumi.rotation.y = state.ry;
        if (driveGait && performance.now() - driveGaitAt < 250 && !calibration && layoutPanel.hidden) {
          animateBumi(dt, driveGait.forward, driveGait.side, driveGait.turn, driveGait);
        } else {
          animateBumi(dt, forwardSpeed, sideSpeed, turnSpeed, command);
        }
        if (pulse && (pulse.remaining -= dt) <= 0) pulse = null;

        // Check proximity to students (especially SHY student!) & math star goal
        let nearShy = false;
        if (!inSandbox) furniture.forEach(({ seatGroup, student: st }) => {
          if (!st.avatar.visible) return;
          const { x, z } = seatGroup.position;
          const fromStudentX = state.rx - x;
          const fromStudentZ = state.rz - (z - defaultSeatOffsetZ);
          const dist = Math.hypot(fromStudentX, fromStudentZ);
          if (st.shy) {
            const active = dist < 1.25;
            nearShy = active;
            shySpotRing.material.color.setHex(active ? 0xeab308 : 0xa855f7);
            shySpotRing.scale.setScalar(1 + Math.sin(sec * 3.5) * 0.08);
            drawShyBubble(st.bubble, active);
            // The shy pupil looks down at the desk, then straightens to hold out the pencil.
            const targetLean = active ? 0.015 : 0.03;
            const targetHeadPitch = active ? -0.06 : 0.28;
            const restPitch = studentRestArmPitch - targetLean * 1.6;
            const targetArmLift = active ? -0.75 + Math.sin(sec * 4) * 0.08 : restPitch;
            st.torso.rotation.x += (targetLean - st.torso.rotation.x) * 0.1;
            st.head.rotation.x += (targetHeadPitch - st.head.rotation.x) * 0.1;
            st.rArm.rotation.x += (targetArmLift - st.rArm.rotation.x) * 0.12;
            st.lArm.rotation.x += (restPitch - st.lArm.rotation.x) * 0.12;
            if (active) {
              st.head.rotation.y = Math.max(-0.6, Math.min(0.6, Math.atan2(-fromStudentX, -fromStudentZ) * 0.4));
            } else {
              st.head.rotation.y *= 0.9;
            }
          } else {
            // Other kids turn head gently toward Bumi when nearby & cheer when Bumi dances!
            const watch = dist < 2.2 ? Math.max(-0.5, Math.min(0.5, -fromStudentX * 0.25)) : 0;
            st.head.rotation.y += (watch - st.head.rotation.y) * 0.08;
            const armPitch = state.pose === 'dance' ? -1.4 + Math.sin(sec * 9 + x) * 0.2 : studentRestArmPitch;
            st.lArm.rotation.x += (armPitch - st.lArm.rotation.x) * 0.12;
            st.rArm.rotation.x += (armPitch - st.rArm.rotation.x) * 0.12;
          }
        });

        const atMathGoal = !inSandbox && state.mode === 'math' && Math.hypot(state.rx - starGoal.position.x, state.rz - starGoal.position.z) < 0.35;
        starGoal.rotation.y = sec * 2.2;

        if (state.pose === 'tilt' || nearShy) setBumiEmote('bulb');
        else if (state.pose === 'dance' || state.pose === 'cheer' || atMathGoal) setBumiEmote('star');
        else setBumiEmote('');

        // Teacher remote pulse animation
        if (state.remoteFlash > 0) {
          state.remoteFlash -= dt;
          const p = 1 - state.remoteFlash / 0.35;
          signalRing.scale.setScalar(1 + p * 2.5);
          signalRing.material.opacity = Math.max(0, 0.75 * (1 - p));
          teacherRemote.position.y = 1.120 - Math.sin(p * Math.PI) * 0.004;
        } else {
          signalRing.material.opacity = 0;
          teacherRemote.position.y = 1.120;
        }

        activeCamera = camMode === 'first-person' ? firstPersonCamera : camera;
        if (activeCamera === firstPersonCamera) {
          // Start just ahead of the visor and tilt down slightly to keep the floor in view.
          const forwardX = Math.sin(state.ry);
          const forwardZ = Math.cos(state.ry);
          firstPersonCamera.position.set(state.rx + forwardX * 0.16, 0.875, state.rz + forwardZ * 0.16);
          firstPersonCamera.lookAt(state.rx + forwardX, 0.73, state.rz + forwardZ);
        } else if (camMode === 'follow' && !robotDrag && !sandbox?.dragging) {
          const desiredPos = new T.Vector3(
            state.rx - Math.sin(state.ry) * 2.4,
            1.85,
            state.rz - Math.cos(state.ry) * 2.4
          );
          camera.position.lerp(desiredPos, 0.08);
          if (controls) controls.target.lerp(new T.Vector3(state.rx, 0.75, state.rz), 0.12);
          else camera.lookAt(state.rx, 0.75, state.rz);
        }
        if (activeCamera === camera && !robotDrag && !sandbox?.dragging) controls?.update();
        positionRoomHandles();
        positionActions();

        renderer.render(inSandbox ? sandbox.scene : scene, activeCamera);
        if (footstepPending) {
          footstepPending = false;
          onFootstep?.();
        }
        rafId = requestAnimationFrame(animate);
      }
      rafId = requestAnimationFrame(animate);

      simCtrl = {
        get scene() { return inSandbox ? 'sandbox' : 'classroom'; },
        changeScene,
        handleSandboxKey: key => inSandbox && sandbox.key(key),
        followCommandPose,
        get driveBlocked() { return driveBlocked; },
        get layoutState() { return { layout, room: { roomWidth: layout.roomWidth, roomDepth: layout.roomDepth } }; },
        positionActions,
        applyCloudLayout,
        beginCalibration,
        applySync,
        startPosition,
        cameraResult,
        cancelCalibration(id) {
          if (calibration && !calibration.saving && (id === undefined || calibration.syncId === id)) endCalibration(false);
        },
        setTwinIndicator(color) {
          twinRing.visible = color !== null;
          if (color !== null) twinRing.material.color.setHex(color);
        },
        setLayoutSaveResult(saved, calibrationId) {
          if (calibrationId !== undefined) {
            if (!calibration?.saving || calibration.saving !== calibrationId) return;
            if (saved) {
              layout = calibration.submittedLayout;
              if (calibration.syncId) resetRobot(calibration.submitted);
              endCalibration(true);
            } else if (calibration.syncId) {
              endCalibration(false, '位置和基准未能保存到本机，请重试。原有基准保持不变。');
            } else {
              calibration.saving = null;
              updateCalibrationControls();
              calibrationStatus.textContent = '未能保存到本机。请重试，或取消校准。';
            }
            return;
          }
          saveFailed = !saved;
          report();
        },
        setTelevisionImage(image) {
          drawTelevision(sbCtx, 0, 0, sbCanvas.width, sbCanvas.height, image);
          sbTex.needsUpdate = true;
        },
        cancelLayoutInteraction() {
          if (layoutPanel.hidden) return false;
          if (numberDrag) finishNumberDrag(true);
          else if (drag) finishDrag();
          else setEditing(false);
          return true;
        },
        pause() {
          if (paused) return;
          paused = true;
          cancelAnimationFrame(rafId);
          stopInput();
          cancelDrag();
        },
        resume() {
          if (!paused) return;
          paused = false;
          prevTime = performance.now();
          resize();
          rafId = requestAnimationFrame(animate);
        },
        dispose() {
          paused = true;
          cancelAnimationFrame(rafId);
          cancelDrag();
          window.removeEventListener('blur', cancelDrag);
          sandbox?.dispose();
          ro?.disconnect();
          controls?.dispose();
          twinRing.geometry.dispose();
          twinRing.material.dispose();
          sbTex.dispose();
          for (const material of [chestFinish, glass, thighFinish, shinFinish]) {
            material.map.dispose();
            material.dispose();
          }
          renderer.dispose();
        }
      };

      cameraButtons.forEach(btn => {
        btn.addEventListener('click', () => {
          sandbox?.cancel();
          camMode = btn.dataset.simCam;
          cameraButtons.forEach(b => b.setAttribute('aria-pressed', String(b === btn)));
          const firstPerson = camMode === 'first-person';
          activeCamera = firstPerson ? firstPersonCamera : camera;
          if (controls) controls.enabled = !firstPerson && !robotDrag;
          stageEl.classList.toggle('sim3d-first-person', firstPerson);
          if (camMode === 'overview') frameOverview(false);
        });
      });
    }

    return {
      get scene() { return simCtrl?.scene; },
      changeScene: (next, reset) => simCtrl?.changeScene?.(next, reset) ?? false,
      handleSandboxKey: key => simCtrl?.handleSandboxKey?.(key),
      setTwinState(reading) {
        const available = reading?.available === true;
        const connected = available && typeof reading.deviceName === 'string';
        let text = available ? '实体 Bumi 未连接' : '实体 Bumi 状态暂不可用';
        if (!available && reading?.error) text += ' · ' + reading.error;
        let color = null;
        simCtrl?.followCommandPose?.(connected ? reading.commandPose : null);
        if (connected) {
          const { battery, status, statusLabel } = reading;
          const percent = Number.isInteger(battery) && battery >= 0 && battery <= 100 ? `${battery}%` : '待上报';
          const mode = Number.isInteger(status) ? `${statusLabel || '状态码'}（${status}）` : '待上报';
          text = `实体 ${reading.deviceName || 'Bumi'} · 最近上报 · 电量 ${percent} · 运行状态 ${mode}`;
          if (reading.telemetryError) text += ' · ' + reading.telemetryError;
          if (reading.commandPose) text += simCtrl?.driveBlocked
            ? ' · 预计位置与场景障碍冲突，请检查布置' : ' · 位姿按运动指令估算';
          // Last reported gait is a mode, not evidence of a step or a position.
          color = twinStatusColors[status] ?? 0x75848a;
        }
        if (twinStatus.textContent !== text) twinStatus.textContent = text;
        simCtrl?.setTwinIndicator?.(color);
      },
      pause: () => simCtrl?.pause(),
      resume: () => simCtrl?.resume(),
      setMode: mode => {
        if (!['english', 'chinese', 'math'].includes(mode)) return;
        state.mode = mode;
        syncSceneMode();
      },
      setLayoutSaveResult: (saved, id) => simCtrl?.setLayoutSaveResult?.(saved, id),
      get calibrating() { return !calibrationPanel.hidden; },
      beginSync: id => simCtrl?.beginCalibration?.(id),
      applySync: (id, pose, baseline) => simCtrl?.applySync?.(id, pose, baseline),
      get layoutState() { return simCtrl?.layoutState; },
      applyCloudLayout: (layout, requestId) => simCtrl?.applyCloudLayout(layout, requestId) ?? { ok: false, error: '教室尚未准备好。' },
      cameraResult: result => simCtrl?.cameraResult?.(result),
      cancelCalibration: id => simCtrl?.cancelCalibration?.(id),
      setTelevisionImage: image => simCtrl.setTelevisionImage(image),
      setRemoteMotion,
      stopInput,
      stopAction,
      get editingLayout() { return !layoutPanel.hidden; },
      cancelLayoutInteraction: () => simCtrl?.cancelLayoutInteraction?.() ?? false,
      dispose: () => {
        stopInput();
        clearTimeout(flashTimer);
        window.removeEventListener('keydown', onKeyDown);
        window.removeEventListener('keyup', onKeyUp);
        simCtrl?.dispose();
      }
    };
  };
})();
