const test = require("node:test");
const assert = require("node:assert/strict");
const { renderer } = require("./helpers/desktop-renderer.cjs");

for (const implementation of ["typescript", "rust-init-script"]) {
  for (const platform of ["darwin", "win32"]) {
    test(`${implementation} ${platform}: devices update independently and open their own panels when connected`, async () => {
      let status = { xiaomiRemoteConnected: true, bumiConnected: false };
      const timers = new Set();
      const bar = renderer(implementation, platform, false, false, {
        classroomToolbar: true,
        invoke(command) {
          return Promise.resolve(command === "desktop_classroom_device_status" ? { access: "granted", ...status } : true);
        },
        setTimeout(callback, delay) {
          assert.equal(delay, 3000);
          timers.add(callback);
          return callback;
        },
        clearTimeout(callback) { timers.delete(callback); },
      });
      const remote = bar.element('[data-device="xiaomiRemoteConnected"]');
      const robot = bar.element('[data-device="bumiConnected"]');
      const classroom = bar.element(".open-classroom");
      assert.equal(bar.element(".classroom-tools").parentElement, bar.element(".right"));
      assert.deepEqual([remote.dataset.state, robot.dataset.state], ["unknown", "unknown"]);
      await new Promise(resolve => setImmediate(resolve));
      assert.deepEqual([remote.dataset.state, robot.dataset.state], ["connected", "disconnected"]);
      assert.equal(remote.title, "小米语音遥控器：已连接");
      assert.equal(robot.getAttribute("aria-label"), "Bumi 机器人：未连接");
      assert.equal(robot.dataset.boxConnected, "false", "older hosts omit the box state");

      const refresh = [...timers][0];
      assert.ok(refresh, "status refresh is scheduled while the document is visible");
      status = { xiaomiRemoteConnected: false, bumiConnected: false, boxConnected: true };
      await refresh();
      assert.equal(robot.dataset.boxConnected, "true");
      assert.equal(robot.dataset.state, "disconnected");
      assert.equal(robot.getAttribute("aria-label"), "Bumi 机器人：未连接，感知盒子已连接");
      assert.equal(remote.dataset.boxConnected, undefined);
      bar.document.documentElement.lang = "en";
      bar.mutation(bar.document.documentElement, "lang");
      assert.equal(robot.title, "Bumi robot: Disconnected, perception box connected");
      bar.document.documentElement.lang = "zh-CN";
      bar.mutation(bar.document.documentElement, "lang");

      status = { xiaomiRemoteConnected: true, bumiConnected: true, boxConnected: false };
      await refresh();
      assert.deepEqual([remote.dataset.state, robot.dataset.state], ["connected", "connected"]);
      assert.equal(robot.dataset.boxConnected, "false");
      assert.equal(robot.title, "Bumi 机器人：已连接");
      status = { xiaomiRemoteConnected: false, bumiConnected: true };
      await refresh();
      assert.deepEqual([remote.dataset.state, robot.dataset.state], ["disconnected", "connected"]);

      bar.document.hidden = true;
      bar.fire(bar.document, "visibilitychange");
      assert.equal(timers.size, 0);
      status = { xiaomiRemoteConnected: null, bumiConnected: false };
      bar.document.hidden = false;
      bar.fire(bar.document, "visibilitychange");
      await new Promise(resolve => setImmediate(resolve));
      bar.document.documentElement.lang = "en";
      bar.mutation(bar.document.documentElement, "lang");
      assert.equal(remote.title, "Xiaomi voice remote: Status unavailable");
      assert.equal(robot.title, "Bumi robot: Disconnected");
      assert.equal(classroom.getAttribute("aria-label"), "Open Virtual Classroom");

      const detail = () => bar.element(".classroom-device-status-detail").textContent;
      const names = () => bar.element(".classroom-device-status-names").textContent;
      const action = () => bar.element(".classroom-device-action");
      const menuCommands = () => bar.calls.filter(call => call.command === "desktop_run_menu_command").map(call => call.args.id);
      status = {
        xiaomiRemoteConnected: true,
        xiaomiRemoteNames: ["Xiaomi RC003", "Xiaomi RC001"],
        bumiConnected: false,
      };
      bar.fire(bar.child(remote, "svg"), "click");
      assert.equal(remote.type, "button");
      assert.equal(remote.getAttribute("aria-expanded"), "true");
      assert.equal(detail(), "Checking Bluetooth connection…");
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(detail(), "Bluetooth connected");
      assert.equal(names(), "Xiaomi RC003\nXiaomi RC001");
      assert.equal(action().textContent, "Open Remote Panel");
      assert.equal(action().hidden, false);

      status = { xiaomiRemoteConnected: false, bumiConnected: false };
      await refresh();
      assert.equal(detail(), "Bluetooth disconnected");
      assert.equal(names(), "");
      assert.equal(action().hidden, true);
      bar.fire(action(), "click");
      assert.deepEqual(menuCommands(), []);

      status = { xiaomiRemoteConnected: true, xiaomiRemoteNames: ["Xiaomi RC003"], bumiConnected: false };
      await refresh();
      bar.fire(action(), "click");
      await new Promise(resolve => setImmediate(resolve));
      assert.deepEqual(menuCommands(), ["remote-voice"]);
      assert.equal(remote.getAttribute("aria-expanded"), "false");
      assert.equal(bar.element(".classroom-device-status"), undefined);

      bar.fire(robot, "click");
      assert.equal(remote.getAttribute("aria-expanded"), "false");
      assert.equal(robot.getAttribute("aria-expanded"), "true");
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(detail(), platform === "win32" ? "Connect over Wi-Fi or set up Wi-Fi via Bluetooth." : "Bluetooth disconnected");
      assert.equal(names(), "");
      assert.equal(action().hidden, true);

      status = { xiaomiRemoteConnected: false, bumiConnected: true, bumiName: "Bumi <Classroom>" };
      await [...timers][0]();
      assert.equal(detail(), platform === "win32" ? "Robot connected" : "Bluetooth connected");
      assert.equal(names(), "Bumi <Classroom>");
      bar.document.documentElement.lang = "zh-CN";
      bar.mutation(bar.document.documentElement, "lang");
      assert.equal(detail(), platform === "win32" ? "机器人已连接" : "蓝牙已连接");
      assert.equal(action().textContent, "打开机器人面板");
      assert.equal(action().hidden, false);

      status = { xiaomiRemoteConnected: true, bumiConnected: false };
      await refresh();
      assert.deepEqual([remote.dataset.state, robot.dataset.state], ["connected", "disconnected"]);
      assert.equal(detail(), platform === "win32" ? "请选择 Wi-Fi 连接或蓝牙配网。" : "蓝牙未连接");
      assert.equal(action().hidden, true);
      bar.fire(action(), "click");
      assert.deepEqual(menuCommands(), ["remote-voice"]);

      status = { xiaomiRemoteConnected: true, bumiConnected: true, bumiName: "Bumi <Classroom>" };
      await refresh();
      action().focus();
      bar.fire(action(), "keydown", { key: "Escape" });
      assert.equal(bar.document.activeElement, robot);
      assert.equal(robot.getAttribute("aria-expanded"), "false");
      bar.fire(robot, "click");
      await new Promise(resolve => setImmediate(resolve));
      bar.fire(action(), "click");
      await new Promise(resolve => setImmediate(resolve));
      assert.deepEqual(menuCommands(), ["remote-voice", "bumi-control"]);
      assert.equal(robot.getAttribute("aria-expanded"), "false");
      assert.equal(bar.element(".classroom-device-status"), undefined);

      bar.fire(remote, "click");
      bar.fire(bar.document.body, "pointerdown");
      assert.equal(remote.getAttribute("aria-expanded"), "false");
      assert.equal(bar.element(".classroom-device-status"), undefined);

      bar.calls.length = 0;
      for (const control of [remote, robot, classroom]) bar.doubleClick(bar.child(control, "svg"));
      assert.deepEqual(bar.actions(), []);
      bar.fire(bar.child(classroom, "svg"), "click");
      assert.deepEqual(bar.actions(), ["desktop_run_menu_command"]);
      assert.equal(bar.calls[0].args.id, "bumi-classroom");
      bar.fire(bar.window, "pagehide");
      assert.equal(timers.size, 0);
    });
  }
}

for (const implementation of ["typescript", "rust-init-script"]) {
  const flush = () => new Promise(resolve => setImmediate(resolve));
  const token = implementation === "rust-init-script" ? "fixture-launch-token" : "";
  const robotA = { id: "nearby-a", name: "Bumi A" };
  const robotB = { id: "nearby-b", name: "Bumi B" };

  test(`${implementation}: Windows Bumi bridge reports state, handles clicks during a poll, and preserves a manual stop`, async () => {
    const status = { access: "granted", bumiConnected: false };
    const info = { name: "bumi-mcp-npl-ble-bridge", supported: true, running: true };
    let delayedPoll;
    let delay = false;
    const bar = renderer(implementation, "win32", false, false, {
      classroomToolbar: true,
      async invoke(command, args) {
        if (command === "desktop_classroom_device_status") return status;
        if (command !== "desktop_bumi_bridge") return true;
        if (args.action === "status" && delay) return new Promise(resolve => { delayedPoll = resolve; });
        if (args.action === "stop") info.running = false;
        if (args.action === "start") info.running = true;
        return { ...info };
      },
      setTimeout() {},
      clearTimeout() {},
    });
    const actions = () => bar.calls.filter(call => call.command === "desktop_bumi_bridge").map(call => call.args);
    await flush();
    assert.deepEqual(actions(), [], "no bridge polls when closed");
    bar.fire(bar.element('[data-device="bumiConnected"]'), "click");
    await flush();
    const label = bar.element(".classroom-bridge-name");
    const toggle = bar.element(".classroom-bridge-toggle");
    const view = bar.element(".classroom-bridge-view");
    assert.equal(label.textContent, info.name);
    assert.equal(label.dataset.state, "running");
    assert.equal(toggle.textContent, "停止");
    assert.equal(view.textContent, "查看");
    assert.deepEqual(actions(), [{ token, action: "status", english: false }]);

    delay = true;
    bar.fire(bar.window, "focus");
    await flush();
    bar.fire(toggle, "click");
    bar.fire(toggle, "click");
    assert.equal(toggle.disabled, true);
    await flush();
    delayedPoll({ ...info, running: true });
    delay = false;
    await flush();
    assert.equal(label.dataset.state, "stopped");
    assert.equal(toggle.textContent, "启动");
    assert.equal(toggle.disabled, false);
    bar.fire(bar.window, "focus");
    await flush();
    assert.equal(label.dataset.state, "stopped");
    bar.document.documentElement.lang = "en";
    bar.mutation(bar.document.documentElement, "lang");
    assert.equal(toggle.textContent, "Start");
    assert.equal(view.textContent, "View");
    bar.fire(view, "click");
    await flush();
    assert.deepEqual(actions().at(-1), { token, action: "view", english: true });
    bar.fire(toggle, "click");
    await flush();
    assert.equal(toggle.textContent, "Stop");
    assert.deepEqual(actions().map(call => call.action), ["status", "status", "stop", "status", "view", "start"]);

    status.access = "unavailable";
    bar.fire(bar.window, "focus");
    await flush();
    assert.equal(bar.element(".classroom-bridge").hidden, true);
    bar.fire(view, "click");
    assert.equal(actions().length, 6);
  });

  test(`${implementation}: an older MCP keeps Windows Wi-Fi setup available and the bridge out of the remote panel`, async () => {
    const { bar, connect, menuCalls } = await openRobotPopover(() => assert.fail("unexpected BLE"), "win32");
    assert.equal(bar.element(".classroom-bridge-toggle").disabled, true);
    assert.equal(bar.element(".classroom-bridge-view").disabled, false);
    assert.match(bar.element(".classroom-bridge-error").textContent, /更新 Windows 版 Rust MCP/);
    bar.fire(connect, "click");
    await flush();
    assert.deepEqual(menuCalls(), [{ id: "bumi-control", connectDevice: token }]);
    bar.fire(bar.element('[data-device="xiaomiRemoteConnected"]'), "click");
    await flush();
    assert.equal(bar.element(".classroom-bridge").hidden, true);
    assert.equal(bar.calls.filter(call => call.command === "desktop_bumi_bridge").length, 1);
  });

  async function openRobotPopover(handleConnection, platform = "darwin") {
    const status = { access: "granted", xiaomiRemoteConnected: true, bumiConnected: false };
    const bar = renderer(implementation, platform, false, false, {
      classroomToolbar: true,
      invoke(command, args) {
        if (command === "desktop_classroom_device_status") return Promise.resolve(status);
        if (command === "desktop_bumi_connection") return handleConnection(args.request, status);
        return Promise.resolve(true);
      },
      setTimeout() {},
      clearTimeout() {},
    });
    const trigger = bar.element('[data-device="bumiConnected"]');
    await flush();
    bar.fire(trigger, "click");
    assert.equal(bar.element(".classroom-device-connect").hidden, true);
    await flush();
    return {
      bar, trigger,
      connect: bar.element(".classroom-device-connect"),
      settings: bar.element(".classroom-device-settings"),
      detail: bar.element(".classroom-device-status-detail"),
      connectionCalls: () => bar.calls.filter(call => call.command === "desktop_bumi_connection").map(call => call.args),
      menuCalls: () => bar.calls.filter(call => call.command === "desktop_run_menu_command").map(call => call.args),
    };
  }

  for (const platform of ["win32", "windows"]) {
    test(`${implementation} ${platform}: Connect Robot opens Wi-Fi setup`, async () => {
      const { bar, trigger, connect, connectionCalls, menuCalls } = await openRobotPopover(
        () => assert.fail("Windows toolbar started a direct BLE operation"), platform,
      );
      bar.fire(connect, "click");
      await flush();
      assert.deepEqual(connectionCalls(), []);
      assert.deepEqual(menuCalls(), [{ id: "bumi-control", connectDevice: token }]);
      assert.equal(trigger.getAttribute("aria-expanded"), "false");
    });
  }

  test(`${implementation}: a single Bumi connects and updates its popover without opening the console`, async () => {
    let finishScan;
    let finishConnect;
    const scan = new Promise(resolve => { finishScan = resolve; });
    const connection = new Promise(resolve => { finishConnect = resolve; });
    const { bar, trigger, connect, settings, detail, connectionCalls, menuCalls } = await openRobotPopover(
      request => request.operation === "scan" ? scan : connection,
    );
    assert.equal(connect.textContent, "连接机器人");
    bar.fire(connect, "click");
    assert.equal(connect.disabled, true);
    assert.match(detail.textContent, /搜索|查找|扫描/);
    bar.fire(connect, "click");
    bar.fire(settings, "click");
    assert.deepEqual(connectionCalls(), [{ token, request: { operation: "scan" } }]);
    assert.deepEqual(menuCalls(), []);

    finishScan({ devices: [robotA], connected: null });
    await flush();
    assert.match(detail.textContent, /正在连接/);
    assert.deepEqual(connectionCalls(), [
      { token, request: { operation: "scan" } },
      { token, request: { operation: "connect", id: robotA.id } },
    ]);

    finishConnect({ devices: [robotA], connected: robotA });
    await flush();
    assert.equal(trigger.getAttribute("aria-expanded"), "true");
    assert.equal(trigger.dataset.state, "connected");
    assert.equal(detail.textContent, "蓝牙已连接");
    assert.equal(bar.element(".classroom-device-status-names").textContent, robotA.name);
    assert.equal(connect.hidden, true);
    assert.deepEqual(menuCalls(), []);

    bar.fire(bar.element(".classroom-device-action"), "click");
    await flush();
    assert.deepEqual(menuCalls(), [{ id: "bumi-control" }]);
  });

  test(`${implementation}: a first-use Bluetooth prompt can take focus without losing the requested connection`, async () => {
    for (const focusBeforeScanFinishes of [true, false]) {
      let finishScan;
      const scan = new Promise(resolve => { finishScan = resolve; });
      const { bar, trigger, connect, connectionCalls } = await openRobotPopover((request, status) => {
        if (request.operation === "scan") return scan;
        status.bumiConnected = true;
        status.bumiName = robotA.name;
        return Promise.resolve({ connected: robotA });
      });
      bar.fire(connect, "click");
      bar.fire(bar.window, "blur");
      if (focusBeforeScanFinishes) {
        bar.fire(bar.window, "focus");
        await flush();
      }
      finishScan({ devices: [robotA], connected: null });
      await flush();
      if (!focusBeforeScanFinishes) {
        bar.fire(bar.window, "focus");
        await flush();
      }

      assert.deepEqual(connectionCalls(), [
        { token, request: { operation: "scan" } },
        { token, request: { operation: "connect", id: robotA.id } },
      ]);
      assert.equal(trigger.dataset.state, "connected");
    }
  });

  test(`${implementation}: multiple Bumi devices wait for a choice and keep failures in the popover`, async () => {
    const devices = [robotA, robotB];
    const failure = "测试：机器人拒绝连接。";
    const { bar, trigger, connect, settings, connectionCalls, menuCalls } = await openRobotPopover(request => (
      request.operation === "scan"
        ? Promise.resolve({ devices, connected: null })
        : Promise.reject(failure)
    ));
    bar.fire(connect, "click");
    await flush();
    assert.deepEqual(connectionCalls(), [{ token, request: { operation: "scan" } }]);
    const picker = bar.element(".classroom-device-picker");
    assert.equal(picker.tagName, "SELECT");
    const options = bar.elements("option").filter(option => option.parentElement === picker && option.value);
    assert.deepEqual(options.map(option => [option.value, option.textContent]), devices.map(device => [device.id, device.name]));
    assert.equal(connect.disabled, true);
    bar.fire(connect, "click");
    assert.equal(connectionCalls().length, 1, "the unselected placeholder cannot start a connection");

    picker.value = robotB.id;
    bar.fire(picker, "change");
    assert.equal(connectionCalls().length, 1, "choosing an entry does not send a connection yet");
    bar.fire(connect, "click");
    await flush();
    assert.deepEqual(connectionCalls().at(-1), { token, request: { operation: "connect", id: robotB.id } });
    assert.equal(trigger.getAttribute("aria-expanded"), "true");
    const error = bar.element(".classroom-device-action-error");
    assert.equal(error.hidden, false);
    assert.ok(error.textContent.includes(failure));
    assert.equal(connect.disabled, false);
    assert.deepEqual(menuCalls(), []);

    bar.fire(settings, "click");
    await flush();
    assert.deepEqual(menuCalls(), [{ id: "bumi-control" }]);
  });

  test(`${implementation}: a scan result cannot start a Bumi connection after its popover closes`, async () => {
    let finishScan;
    const scan = new Promise(resolve => { finishScan = resolve; });
    const { bar, trigger, connect, connectionCalls, menuCalls } = await openRobotPopover(() => scan);
    bar.fire(connect, "click");
    bar.fire(connect, "keydown", { key: "Escape" });
    assert.equal(trigger.getAttribute("aria-expanded"), "false");
    assert.equal(bar.document.activeElement, trigger);
    bar.fire(trigger, "click");
    await flush();

    finishScan({ devices: [robotA], connected: null });
    await flush();
    assert.deepEqual(connectionCalls(), [{ token, request: { operation: "scan" } }]);
    assert.deepEqual(menuCalls(), []);
    assert.equal(trigger.dataset.state, "disconnected");
  });

  async function openRemotePopover(xiaomiRemoteConnected, handleConnection) {
    const status = {
      access: "granted",
      xiaomiRemoteConnected,
      xiaomiRemoteNames: xiaomiRemoteConnected ? ["Xiaomi RC003"] : [],
      bumiConnected: false,
      remoteVoice: { state: "idle", devices: [], error: "" },
    };
    const bar = renderer(implementation, "win32", false, false, {
      classroomToolbar: true,
      invoke(command, args) {
        if (command === "desktop_classroom_device_status") return Promise.resolve({ ...status });
        if (command === "desktop_remote_voice_connection") return handleConnection(args, status);
        return Promise.resolve(true);
      },
      setTimeout() {},
      clearTimeout() {},
    });
    await flush();
    const trigger = bar.element('[data-device="xiaomiRemoteConnected"]');
    bar.fire(trigger, "click");
    assert.equal(bar.element(".classroom-device-connect").hidden, true, "hide connection while checking");
    await flush();
    return {
      bar, trigger, status,
      connect: bar.element(".classroom-device-connect"),
      detail: bar.element(".classroom-device-status-detail"),
      refresh: async () => {
        bar.fire(bar.window, "focus");
        await flush();
      },
      connectionCalls: () => bar.calls.filter(call => call.command === "desktop_remote_voice_connection").map(call => call.args),
      menuCalls: () => bar.calls.filter(call => call.command === "desktop_run_menu_command").map(call => call.args),
    };
  }

  test(`${implementation}: an idle remote can start voice input despite a stale OS connection report`, async () => {
    let finishStart;
    const start = new Promise(resolve => { finishStart = resolve; });
    const { bar, trigger, status, connect, detail, refresh, connectionCalls, menuCalls } =
      await openRemotePopover(true, () => start);
    assert.equal(trigger.dataset.state, "disconnected");
    assert.equal(connect.textContent, "连接遥控器");
    assert.equal(connect.hidden, false);
    assert.equal(bar.element(".classroom-device-action").hidden, true);
    assert.equal(bar.element(".classroom-device-settings").hidden, false);
    bar.fire(connect, "click");
    assert.ok(connect.hidden || connect.disabled);
    assert.match(detail.textContent, /搜索|查找|连接|扫描/);
    bar.fire(connect, "click");
    bar.fire(bar.window, "blur");
    assert.equal(trigger.getAttribute("aria-expanded"), "true");
    assert.deepEqual(connectionCalls(), [{ token, id: null }]);
    assert.deepEqual(menuCalls(), []);

    status.remoteVoice = { state: "searching", devices: [], error: "" };
    finishStart(status.remoteVoice);
    await flush();
    assert.ok(connect.hidden || connect.disabled);
    status.remoteVoice = { state: "connecting", devices: [], error: "" };
    await refresh();
    assert.match(detail.textContent, /正在连接/);
    status.remoteVoice = { state: "connected", devices: [], error: "" };
    await refresh();
    assert.equal(trigger.getAttribute("aria-expanded"), "true");
    assert.equal(trigger.dataset.state, "connected");
    assert.match(detail.textContent, /已连接|已就绪/);
    assert.equal(bar.element(".classroom-device-status-names").textContent, "Xiaomi RC003");
    assert.equal(connect.hidden, true);
    assert.deepEqual(menuCalls(), []);

    const panel = bar.element(".classroom-device-action");
    assert.equal(panel.hidden, false);
    bar.fire(panel, "click");
    await flush();
    assert.deepEqual(menuCalls(), [{ id: "remote-voice" }]);
    assert.equal(trigger.getAttribute("aria-expanded"), "false");
  });

  test(`${implementation}: live remote disconnection overrides a stale OS connection report`, async () => {
    const { bar, trigger, status, detail, refresh, menuCalls } =
      await openRemotePopover(true, () => assert.fail("a disconnected session must not connect without a click"));
    status.remoteVoice = { state: "connected", devices: [], error: "" };
    await refresh();
    assert.equal(trigger.dataset.state, "connected");
    const panel = bar.element(".classroom-device-action");
    assert.equal(panel.hidden, false);
    bar.fire(panel, "click");
    await flush();
    assert.deepEqual(menuCalls(), [{ id: "remote-voice" }]);

    status.remoteVoice = { state: "reconnecting", devices: [], error: "遥控器蓝牙已断开。" };
    bar.fire(trigger, "click");
    await flush();
    assert.equal(trigger.dataset.state, "disconnected");
    assert.equal(trigger.title, "小米语音遥控器：未连接");
    assert.equal(detail.textContent, "正在恢复遥控器连接…");
    assert.equal(bar.element(".classroom-device-action").hidden, true);
    assert.equal(bar.element(".classroom-device-status-names").textContent, "");
    assert.equal(bar.element(".classroom-device-action-error").textContent, "遥控器蓝牙已断开。");

    status.remoteVoice = { state: "idle", devices: [], error: "" };
    await refresh();
    assert.equal(trigger.dataset.state, "disconnected");
    assert.equal(detail.textContent, "蓝牙未连接");
    const settings = bar.element(".classroom-device-settings");
    assert.equal(settings.hidden, false);
    bar.fire(settings, "click");
    await flush();
    assert.deepEqual(menuCalls(), [{ id: "remote-voice" }, { id: "remote-voice" }]);

    status.remoteVoice = { state: "connected", devices: [], error: "" };
    await refresh();
    bar.fire(trigger, "click");
    await flush();
    assert.equal(trigger.dataset.state, "connected");
    assert.equal(detail.textContent, "遥控器已就绪");
    assert.equal(bar.element(".classroom-device-status-names").textContent, "Xiaomi RC003");
    bar.fire(bar.window, "pagehide");
  });

  test(`${implementation}: remote discovery presents a choice and shows failures without a panel`, async () => {
    const devices = [{ id: "remote-a", name: "Xiaomi Remote" }, { id: "remote-b", name: "Xiaomi Remote" }];
    const failure = "未找到遥控器，请按键唤醒后再试。";
    const { bar, trigger, status, connect, detail, refresh, connectionCalls, menuCalls } =
      await openRemotePopover(false, (args, status) => {
        status.remoteVoice = { state: args.id ? "connecting" : "searching", devices: [], error: "" };
        return Promise.resolve(status.remoteVoice);
      });
    bar.fire(connect, "click");
    await flush();
    status.remoteVoice = { state: "select", devices, error: "" };
    await refresh();
    const picker = bar.element(".classroom-device-picker");
    assert.equal(picker.hidden, false);
    const options = picker.children.filter(option => option.value);
    assert.deepEqual(options.map(option => option.value), devices.map(device => device.id));
    options.forEach((option, index) => assert.ok(option.textContent.includes(devices[index].name)));
    assert.equal(new Set(options.map(option => option.textContent)).size, devices.length);
    assert.equal(connect.disabled, true);
    assert.equal(detail.textContent, "发现多只遥控器，请选择一只。", "two remotes are described as multiple");
    bar.document.documentElement.lang = "en";
    bar.mutation(bar.document.documentElement, "lang");
    assert.equal(detail.textContent, "Multiple remotes found. Choose one to connect.");
    bar.document.documentElement.lang = "zh-CN";
    bar.mutation(bar.document.documentElement, "lang");
    assert.equal(detail.textContent, "发现多只遥控器，请选择一只。");
    bar.fire(connect, "click");
    assert.deepEqual(connectionCalls(), [{ token, id: null }]);

    picker.value = devices[1].id;
    bar.fire(picker, "change");
    await refresh();
    assert.equal(picker.value, devices[1].id);
    assert.equal(connect.disabled, false);
    assert.equal(connectionCalls().length, 1);
    bar.fire(connect, "click");
    await flush();
    assert.deepEqual(connectionCalls(), [{ token, id: null }, { token, id: devices[1].id }]);

    status.remoteVoice = { state: "idle", devices: [], error: failure };
    await refresh();
    const error = bar.element(".classroom-device-action-error");
    assert.equal(error.hidden, false);
    assert.ok(error.textContent.includes(failure));
    assert.equal(trigger.getAttribute("aria-expanded"), "true");
    assert.equal(picker.hidden, true);
    assert.equal(connect.hidden, false);
    assert.equal(connect.disabled, false);
    assert.deepEqual(menuCalls(), []);

    const settings = bar.element(".classroom-device-settings");
    assert.equal(settings.hidden, false);
    bar.fire(settings, "click");
    await flush();
    assert.deepEqual(menuCalls(), [{ id: "remote-voice" }]);
  });

  test(`${implementation}: a single discovered remote is described as one and still needs confirmation`, async () => {
    const devices = [{ id: "remote-a", name: "小米蓝牙语音遥控器" }];
    const failure = "系统尚未恢复遥控器的语音服务，将重新连接。";
    const { bar, status, connect, detail, refresh, connectionCalls, menuCalls } =
      await openRemotePopover(false, (args, status) => {
        status.remoteVoice = args.id
          ? { state: "select", devices, error: failure }
          : { state: "searching", devices: [], error: "" };
        return Promise.resolve(status.remoteVoice);
      });
    bar.fire(connect, "click");
    await flush();
    assert.match(detail.textContent, /搜索/);
    status.remoteVoice = { state: "select", devices, error: failure };
    await refresh();
    const picker = bar.element(".classroom-device-picker");
    assert.equal(picker.hidden, false);
    const options = picker.children.filter(option => option.value);
    assert.equal(options.length, 1, "the list holds exactly the one remote the backend offered");
    assert.deepEqual(options.map(option => [option.value, option.textContent]), devices.map(device => [device.id, device.name]));
    assert.equal(detail.textContent, "发现一只遥控器，请确认后连接。", "one remote is not described as multiple");
    assert.equal(bar.element(".classroom-device-action-error").textContent, failure);
    assert.equal(connect.disabled, true, "a lone remote is still confirmed explicitly");
    bar.fire(connect, "click");
    assert.deepEqual(connectionCalls(), [{ token, id: null }]);

    picker.value = devices[0].id;
    bar.fire(picker, "change");
    await refresh();
    assert.equal(picker.value, devices[0].id);
    assert.equal(connect.disabled, false);
    assert.equal(detail.textContent, "发现一只遥控器，请确认后连接。", "choosing the lone remote keeps the accurate copy");
    bar.fire(connect, "click");
    await flush();
    assert.deepEqual(connectionCalls(), [{ token, id: null }, { token, id: devices[0].id }]);
    // A failed attempt re-offers the same single remote beside its error.
    assert.equal(picker.hidden, false);
    assert.equal(picker.children.filter(option => option.value).length, 1);
    assert.equal(detail.textContent, "发现一只遥控器，请确认后连接。");
    assert.equal(bar.element(".classroom-device-action-error").textContent, failure);
    assert.equal(connect.disabled, false);

    bar.document.documentElement.lang = "en";
    bar.mutation(bar.document.documentElement, "lang");
    assert.equal(detail.textContent, "One remote found. Confirm it to connect.");
    assert.deepEqual(menuCalls(), []);
  });

  test(`${implementation}: a host without remote connection status still offers remote settings`, async () => {
    const { bar, status, connect, refresh, connectionCalls, menuCalls } =
      await openRemotePopover(false, () => assert.fail("legacy host cannot connect directly"));
    delete status.remoteVoice;
    await refresh();
    assert.equal(connect.hidden, true);
    bar.fire(connect, "click");
    assert.deepEqual(connectionCalls(), []);

    const settings = bar.element(".classroom-device-settings");
    assert.equal(settings.hidden, false);
    bar.fire(settings, "click");
    await flush();
    assert.deepEqual(menuCalls(), [{ id: "remote-voice" }]);
  });

  test(`${implementation}: locked classroom controls explain access and launch no commands`, async () => {
    let status = { access: "signInRequired" };
    const bar = renderer(implementation, "darwin", false, false, {
      classroomToolbar: true,
      invoke(command) {
        return Promise.resolve(command === "desktop_classroom_device_status" ? status : true);
      },
      setTimeout() {},
      clearTimeout() {},
    });
    const tools = [bar.element('[data-device="xiaomiRemoteConnected"]'),
      bar.element('[data-device="bumiConnected"]'), bar.element(".open-classroom")];
    for (const [access, message] of [
      ["signInRequired", "请登录 Keepwork SVIP 账号后使用。"],
      ["svipRequired", "此功能仅限 Keepwork SVIP 会员使用。"],
      [undefined, "暂时无法验证 SVIP 会员资格，请稍后重试。"],
    ]) {
      status = { access, xiaomiRemoteConnected: true, bumiConnected: true, remoteVoice: { state: "idle" } };
      await flush();
      bar.fire(bar.document, "aichat:auth-changed");
      await flush();
      for (const tool of tools) {
        bar.fire(tool, "click");
        assert.equal(bar.element(".classroom-device-status-detail").textContent, message);
        assert.equal(bar.element(".classroom-device-action").hidden, true);
        assert.equal(bar.element(".classroom-device-connect").hidden, true);
        assert.equal(bar.element(".classroom-device-settings").hidden, true);
        bar.fire(tool, "click");
      }
    }
    assert.equal(bar.calls.some(call => [
      "desktop_run_menu_command", "desktop_bumi_connection", "desktop_remote_voice_connection",
    ].includes(call.command)), false);
  });

  for (const platform of ["win32", "windows", "linux"]) {
    test(`${implementation} ${platform}: frameless window buttons remain visible and dispatch only their own action`, () => {
      const bar = renderer(implementation, platform);
      const actions = ["minimize", "toggle-maximize", "close"];
      assert.equal(bar.elements("button[data-window-action]").length, actions.length);
      for (const action of actions) {
        const button = bar.element(`button[data-window-action="${action}"]`);
        assert.ok(button, `${action} must be present in the frameless titlebar`);
        assert.equal(button.type, "button");
        assert.ok(button.getAttribute("aria-label"), `${action} needs an accessible label`);
        assert.match(button.innerHTML, /<svg[\s>]/, `${action} needs a visible icon`);
        const iconPath = bar.child(bar.child(button, "svg"), "path");
        bar.doubleClick(iconPath);
        assert.deepEqual(bar.actions(), [], `${action} must never start dragging or maximize on mousedown`);
        assert.equal(bar.fire(button, "mousedown").defaultPrevented, false);
        bar.fire(iconPath, "click");
        assert.deepEqual(bar.actions(), [action], `${action} must dispatch exactly once from an icon click`);
        bar.calls.length = 0;
      }
    });
  }

  for (const platform of ["darwin", "macos"]) {
    test(`${implementation} ${platform}: native macOS window buttons are not duplicated`, () => {
      const bar = renderer(implementation, platform);
      assert.equal(bar.elements("button[data-window-action]").length, 0);
    });
  }

  for (const platform of ["darwin", "macos", "win32", "windows", "linux"]) {
    test(`${implementation} ${platform}: closed-shadow title, blank region and host padding toggle exactly once`, () => {
      for (const selector of [".right", ".title", null]) {
        const bar = renderer(implementation, platform);
        assert.equal(bar.host.shadowRoot, null);
        assert.equal(bar.host.testShadow.mode, "closed");
        const target = selector ? bar.element(selector) : bar.host;
        bar.doubleClick(target);
        assert.deepEqual(bar.actions(), ["drag", "toggle-maximize"]);
        assert.equal(bar.maximized(), true);
        bar.calls.length = 0;
        bar.doubleClick(target);
        assert.deepEqual(bar.actions(), ["drag", "toggle-maximize"]);
        assert.equal(bar.maximized(), false, "second double click must restore the window");
      }
    });
  }

  test(`${implementation}: macOS commits on second release while Linux commits on second press`, () => {
    for (const platform of ["darwin", "linux"]) {
      const bar = renderer(implementation, platform);
      const target = bar.element(".right");
      bar.fire(target, "mousedown", { detail: 2 });
      assert.deepEqual(bar.actions(), platform === "darwin" ? [] : ["toggle-maximize"]);
      bar.fire(target, "mouseup", { detail: 2 });
      assert.deepEqual(bar.actions(), ["toggle-maximize"]);
      bar.fire(target, "mouseup", { detail: 2 });
      assert.deepEqual(bar.actions(), ["toggle-maximize"], "orphan mouseup cannot replay a toggle");
    }
  });

  test(`${implementation}: macOS movement, blur, outside release and interactive release cancel maximization`, () => {
    for (const cancel of ["move", "blur", "outside", "button", "new-press", "moved-release"]) {
      const bar = renderer(implementation);
      const target = bar.element(".right");
      bar.fire(target, "mousedown", { detail: 2 });
      if (cancel === "move") {
        bar.fire(bar.document.body, "mousemove", { clientX: 1001 });
        bar.fire(bar.document.body, "mousemove", { clientX: 1000 });
      } else if (cancel === "blur") bar.fire(bar.window, "blur");
      else if (cancel === "outside") bar.fire(bar.document.body, "mouseup", { detail: 2 });
      else if (cancel === "button") bar.fire(bar.element(".refresh"), "mouseup", { detail: 2 });
      else if (cancel === "new-press") bar.fire(bar.element(".address"), "mousedown");
      else bar.fire(target, "mouseup", { detail: 2, clientX: 1001 });
      bar.fire(target, "mouseup", { detail: 2 });
      assert.deepEqual(bar.actions(), [], cancel);
      assert.equal(bar.maximized(), false, cancel);
    }
  });

  test(`${implementation}: address, refresh SVG and menu buttons stay interactive without window gestures`, () => {
    for (const platform of ["darwin", "linux"]) {
      const bar = renderer(implementation, platform);
      const address = bar.element(".address");
      const refresh = bar.element(".refresh");
      const svgPath = bar.child(bar.child(refresh, "svg"), "path");
      for (const target of [address, refresh, svgPath]) bar.doubleClick(target);
      if (platform === "linux") bar.doubleClick(bar.element("button[data-menu-id]"));
      assert.deepEqual(bar.actions(), []);
      assert.equal(bar.fire(address, "mousedown").defaultPrevented, false, "native button defaults remain usable");
      bar.fire(address, "click");
      bar.fire(svgPath, "click");
      assert.deepEqual(bar.actions(), ["open-external", "reload"]);
      assert.equal(bar.calls[0].args.url, "http://localhost:57175/");
    }
  });

  test(`${implementation}: Linux uses a fixed upright vector K even without a bitmap icon`, () => {
    const bar = renderer(implementation, "linux");
    const icon = bar.element(".icon");
    assert.ok(icon, "K must remain visible when no bitmap is supplied");
    assert.equal(icon.tagName, "SPAN");
    assert.match(icon.innerHTML, /<svg[\s>]/);
    assert.match(icon.innerHTML, /<path[\s>]/);
    assert.doesNotMatch(icon.innerHTML, /<text[\s>]|<image[\s>]|transform=/);
    assert.equal(bar.element("img.icon"), undefined);
    const css = bar.elements("style").map(style => style.textContent).find(text => text.includes(".icon"));
    assert.match(css, /\.icon\s*\{[^}]*width:\s*18px/);
    assert.match(css, /\.icon\s*\{[^}]*height:\s*18px/);
  });

  for (const platform of ["win32", "windows"]) {
    test(`${implementation} ${platform}: web chrome mounts once with its offset and keeps theme synchronization`, () => {
      const bar = renderer(implementation, platform);
      assert.ok(bar.host, "Windows uses the themed 34px web titlebar");
      assert.equal(bar.elements("button[data-menu-id]").length, 4);
      assert.ok(bar.document.getElementById("keepwork-desktop-offset"), "web titlebar reserves its 34px client area");
      assert.ok(bar.initialCalls.some(call => call.command === "desktop_sync_theme"));
      bar.document.body.className = "dark";
      bar.fire(bar.window, "aichat:theme-changed");
      assert.ok(bar.calls.some(call => call.command === "desktop_sync_theme" && call.args.dark === true));
      if (implementation === "rust-init-script") {
        assert.ok(Object.isFrozen(bar.window.aichatDesktop), "native chrome cannot remove the v1 bridge");
        assert.equal(bar.fire(bar.document.body, "contextmenu").defaultPrevented, true, "chrome selection guard remains active");
        const input = bar.child(bar.document.body, "input");
        assert.equal(bar.fire(input, "contextmenu").defaultPrevented, false, "composer edit menu remains available");
        for (const role of ["from-user", "from-agent"]) {
          const message = bar.child(bar.document.body, "article");
          message.className = `persona-message ${role}`;
          const sender = bar.child(message, "small");
          const body = bar.child(message, "div");
          body.className = "persona-message-body";
          const content = bar.child(body, "div");
          content.className = "persona-body-content";
          const inlineText = bar.child(content, "strong");
          const receipt = bar.child(body, "details");
          const summary = bar.child(receipt, "summary");
          const execution = bar.child(receipt, "div");
          execution.className = "persona-execution";
          for (const target of [message, sender, body, content, inlineText, summary, execution]) {
            assert.equal(bar.fire(target, "contextmenu").defaultPrevented, false,
              `${role} message text keeps its native copy menu (${target.className || target.tagName})`);
          }
        }
        const navigation = bar.child(bar.document.body, "nav");
        const button = bar.child(navigation, "button");
        assert.equal(bar.fire(button, "contextmenu").defaultPrevented, true, "navigation remains app chrome");
        assert.equal(bar.fire(bar.host, "contextmenu").defaultPrevented, true, "titlebar remains app chrome");
      }
    });
  }

  test(`${implementation}: single primary press drags once and secondary presses do nothing`, () => {
    const bar = renderer(implementation);
    const target = bar.element(".right");
    bar.fire(target, "mousedown");
    bar.fire(target, "mouseup");
    assert.deepEqual(bar.actions(), ["drag"]);
    for (const button of [1, 2]) bar.doubleClick(target, { button });
    assert.deepEqual(bar.actions(), ["drag"]);
  });

  test(`${implementation}: titlebar never mounts inside a child frame`, () => {
    const bar = renderer(implementation, "darwin", true);
    assert.equal(bar.host, null);
    assert.deepEqual(bar.calls, []);
  });

  const themeCalls = bar => bar.calls.filter(call => call.command === "desktop_sync_theme");
  const legacyPalette = (element, document) => ({
    colorScheme: "normal",
    properties: { "--bg-sidebar": document.body.classList.contains("light") ? "#f2f3f7" : "#2b2b2b" },
  });

  test(`${implementation}: legacy AIChat without body.light uses dark chrome even without color-scheme metadata`, () => {
    const bar = renderer(implementation, "windows", false, false, { computedStyle: legacyPalette });
    const theme = bar.initialCalls.find(call => call.command === "desktop_sync_theme");
    assert.equal(theme.args.dark, true);
    assert.equal(bar.host.style.getPropertyValue("--chrome-bg"), "#18181f");
    assert.equal(bar.host.style.getPropertyValue("--chrome-text"), "#d4d4dc");
    assert.equal(bar.host.style.getPropertyValue("--chrome-menu-bg"), "#202028");
  });

  test(`${implementation}: document-only theme events follow AIChat light-class removal and restoration`, () => {
    const bar = renderer(implementation, "darwin", false, false, {
      bodyClass: "light", computedStyle: legacyPalette,
    });
    assert.equal(bar.initialCalls.find(call => call.command === "desktop_sync_theme").args.dark, false);
    assert.equal(bar.host.style.getPropertyValue("--chrome-bg"), "#f2f3f7");
    bar.document.body.classList.remove("light");
    bar.fire(bar.document, "aichat:theme-changed", { bubbles: false, detail: { theme: "dark" } });
    assert.deepEqual(themeCalls(bar).map(call => call.args.dark), [true]);
    assert.equal(bar.host.style.getPropertyValue("--chrome-bg"), "#18181f");
    bar.document.body.classList.add("light");
    bar.fire(bar.document, "aichat:theme-changed", { bubbles: false, detail: { theme: "light" } });
    assert.deepEqual(themeCalls(bar).map(call => call.args.dark), [true, false]);
    assert.equal(bar.host.style.getPropertyValue("--chrome-text"), "#1a1a2e");
  });

  test(`${implementation}: explicit class and data-theme remain authoritative over native or CSS preference`, () => {
    for (const [className, scheme, dark] of [["dark", "light", true], ["light", "dark", false]]) {
      const bar = renderer(implementation, "linux", false, false, {
        bodyClass: className, computedStyle: { colorScheme: scheme }, systemDark: !dark,
      });
      assert.equal(bar.initialCalls.find(call => call.command === "desktop_sync_theme").args.dark, dark);
    }
    const bar = renderer(implementation, "linux");
    bar.document.documentElement.setAttribute("data-theme", "dark");
    bar.mutation(bar.document.documentElement, "data-theme");
    assert.deepEqual(themeCalls(bar).map(call => call.args.dark), [true]);
    bar.document.documentElement.setAttribute("data-theme", "light");
    bar.mutation(bar.document.documentElement, "data-theme");
    assert.deepEqual(themeCalls(bar).map(call => call.args.dark), [true, false]);
  });

  test(`${implementation}: asynchronous stylesheet loading refreshes dark chrome before a page event`, () => {
    const palette = { colorScheme: "normal", properties: {} };
    const bar = renderer(implementation, "windows", false, false, { computedStyle: palette });
    assert.equal(bar.initialCalls.find(call => call.command === "desktop_sync_theme").args.dark, false);
    palette.properties["--bg-sidebar"] = "#2b2b2b";
    const sheet = bar.child(bar.document.head, "link");
    sheet.setAttribute("rel", "stylesheet");
    bar.fire(sheet, "load", { bubbles: false });
    assert.deepEqual(themeCalls(bar).map(call => call.args.dark), [true]);
    assert.equal(bar.host.style.getPropertyValue("--chrome-bg"), "#18181f");
  });

  test(`${implementation}: absent CSS theme defaults to unconfirmed light without following OS changes`, () => {
    const bar = renderer(implementation, "darwin", false, false, {
      computedStyle: { colorScheme: "normal" }, systemDark: true,
    });
    const initial = bar.initialCalls.find(call => call.command === "desktop_sync_theme");
    assert.equal(initial.args.dark, false);
    assert.equal(initial.args.confirmed, false, "a provisional theme cannot overwrite the native preference");
    assert.equal(bar.host.style.getPropertyValue("--chrome-bg"), "#f2f3f7");
    bar.setSystemDark(false);
    bar.setSystemDark(true);
    assert.deepEqual(themeCalls(bar), []);
    bar.document.body.classList.add("dark");
    bar.fire(bar.document, "aichat:theme-changed", { bubbles: false });
    assert.deepEqual(themeCalls(bar).map(call => [call.args.dark, call.args.confirmed]), [[true, true]]);
  });

  test(`${implementation}: startup chrome waits for the native theme snapshot without reporting an OS guess`, () => {
    for (const mode of [{ shell: true }, { startupMarker: true }]) {
      const bar = renderer(implementation, "darwin", false, false, {
        ...mode, systemDark: true, computedStyle: { colorScheme: "dark" },
      });
      assert.equal(bar.host.style.visibility, "hidden");
      assert.equal(bar.initialCalls.some(call => call.command === "desktop_sync_theme"), false);
      bar.fire(bar.window, "load");
      bar.fire(bar.document, "aichat:theme-changed", { bubbles: false });
      bar.setSystemDark(false);
      assert.deepEqual(themeCalls(bar), []);
      assert.equal(bar.document.documentElement.dataset.theme, undefined);
      bar.document.documentElement.dataset.theme = "light";
      bar.fire(bar.document, "aichat:theme-changed", { bubbles: false });
      assert.equal(bar.host.style.visibility, "visible");
      assert.equal(bar.host.style.getPropertyValue("--chrome-bg"), "#f2f3f7");
      assert.deepEqual(themeCalls(bar).map(call => [call.args.dark, call.args.confirmed]), [[false, true]]);
    }
  });

  test(`${implementation}: saved startup theme overrides the opposite system appearance and remains stable`, () => {
    for (const [theme, systemDark, background] of [["light", true, "#f2f3f7"], ["dark", false, "#18181f"]]) {
      const bar = renderer(implementation, "windows", false, false, {
        shell: true, htmlTheme: theme, systemDark,
        computedStyle: { colorScheme: systemDark ? "dark" : "light" },
      });
      assert.equal(bar.host.style.visibility, "visible");
      const initial = bar.initialCalls.find(call => call.command === "desktop_sync_theme");
      assert.equal(initial.args.dark, theme === "dark");
      assert.equal(initial.args.confirmed, true);
      assert.equal(bar.host.style.getPropertyValue("--chrome-bg"), background);
      bar.setSystemDark(!systemDark);
      bar.setSystemDark(systemDark);
      bar.fire(bar.window, "resize");
      assert.equal(bar.document.documentElement.dataset.theme, theme, "chrome never rewrites the native startup preference");
      assert.deepEqual(themeCalls(bar), []);
    }
  });

  test(`${implementation}: actual chat theme changes remain confirmed and independent of the OS`, () => {
    const bar = renderer(implementation, "windows", false, false, {
      bodyClass: "light", systemDark: true, computedStyle: legacyPalette,
    });
    assert.equal(bar.document.documentElement.dataset.theme, undefined, "startup preferences cannot be injected into a real chat document");
    assert.equal(bar.initialCalls.find(call => call.command === "desktop_sync_theme").args.confirmed, true);
    bar.document.body.classList.remove("light");
    bar.fire(bar.document, "aichat:theme-changed", { bubbles: false });
    bar.setSystemDark(false);
    assert.deepEqual(themeCalls(bar).map(call => [call.args.dark, call.args.confirmed]), [[true, true]]);
    bar.document.body.classList.add("light");
    bar.fire(bar.document, "aichat:theme-changed", { bubbles: false });
    assert.deepEqual(themeCalls(bar).map(call => [call.args.dark, call.args.confirmed]), [[true, true], [false, true]]);
  });

  test(`${implementation}: repeated theme, skin and experience signals avoid duplicate native theme updates`, () => {
    const bar = renderer(implementation, "linux", false, false, { computedStyle: legacyPalette });
    for (const type of ["aichat:theme-changed", "aichat:skin-changed", "aichat:experience-changed"]) {
      bar.fire(bar.document, type, { bubbles: false });
      bar.fire(bar.window, type);
    }
    bar.fire(bar.window, "resize");
    assert.deepEqual(themeCalls(bar), []);
  });
}

for (const implementation of ["typescript", "rust-init-script"]) {
  test(`${implementation}: titlebar follows AIChat language changes`, () => {
    const bar = renderer(implementation, "windows");
    bar.document.documentElement.lang = "en";
    bar.fire(bar.document, "aichat:language-changed");
    assert.equal(bar.element(".title").textContent, "KeepWork Second Brain");
    assert.deepEqual(bar.elements("button[data-menu-id]").map(button => button.textContent), ["File", "Edit", "View", "Help"]);
    assert.equal(bar.element(".refresh").getAttribute("aria-label"), "Reload page");
    bar.document.documentElement.lang = "zh-CN";
    bar.fire(bar.document, "aichat:language-changed");
    assert.equal(bar.element(".title").textContent, "KeepWork 第二大脑");
    assert.equal(bar.element('button[data-menu-id="file"]').textContent, "文件");
  });
  test(`${implementation}: macOS title follows language changes`, () => {
    const bar = renderer(implementation, "darwin");
    bar.document.documentElement.lang = "en";
    bar.fire(bar.document, "aichat:language-changed");
    assert.equal(bar.element(".title").textContent, "KeepWork Second Brain");
  });
}

for (const implementation of ["typescript", "rust-init-script"]) {
  test(`${implementation}: macOS serializes native menu language changes`, async () => {
    const resolvers = [];
    const bar = renderer(implementation, "darwin", false, false, {
      invoke(command) {
        if (command === "desktop_set_menu_language") return new Promise(resolve => resolvers.push(resolve));
        return Promise.resolve(true);
      },
    });
    assert.deepEqual(bar.initialCalls.filter(c => c.command === "desktop_set_menu_language").map(c => c.args.language), ["zh-CN"]);
    bar.document.documentElement.lang = "en";
    bar.mutation(bar.document.documentElement, "lang");
    assert.equal(bar.calls.filter(c => c.command === "desktop_set_menu_language").length, 0);
    resolvers.shift()(true);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(bar.calls.filter(c => c.command === "desktop_set_menu_language").map(c => c.args.language), ["en"]);
    bar.document.documentElement.lang = "zh-CN";
    bar.fire(bar.document, "aichat:language-changed");
    resolvers.shift()(true);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(bar.calls.filter(c => c.command === "desktop_set_menu_language").map(c => c.args.language), ["en", "zh-CN"]);
    resolvers.shift()(true);
    await new Promise(resolve => setImmediate(resolve));
    bar.fire(bar.document, "aichat:language-changed");
    assert.equal(bar.calls.filter(c => c.command === "desktop_set_menu_language").length, 2);
  });
  test(`${implementation}: Windows never sends native menu language updates`, () => {
    const bar = renderer(implementation, "windows");
    bar.document.documentElement.lang = "en";
    bar.fire(bar.document, "aichat:language-changed");
    assert.equal([...bar.initialCalls, ...bar.calls].some(c => c.command === "desktop_set_menu_language"), false);
  });
}

test("macOS native menu localizes every Chinese label without changing command wiring", () => {
  const fs = require("node:fs");
  const path = require("node:path");
  const root = path.resolve(__dirname, "..");
  const source = fs.readFileSync(path.join(root, "src-tauri/src/app/host_menu.rs"), "utf8");
  const menu = source.split("pub(super) fn setup_mac_native_menu")[1].split("fn show_host_error")[0];
  const translations = fs.readFileSync(path.join(root, "src-tauri/src/menu.rs"), "utf8").split("pub fn mac_menu_text")[1].split("/// 页面命令")[0];
  const labels = [...menu.matchAll(/mac_menu_text\(language,\s*"([^"]+)"\)/g)].map(m => m[1]);
  assert.ok(labels.length >= 33);
  for (const label of labels) assert.ok(translations.includes(`"${label}" =>`), label);
  for (const [id, shortcut] of [["new-chat", "CmdOrCtrl+N"], ["file:close-window", "CmdOrCtrl+W"], ["zoom-in", "CmdOrCtrl+="], ["tray:quit", "CmdOrCtrl+Q"]]) {
    const entry = menu.slice(menu.indexOf(`"${id}"`));
    assert.ok(entry.indexOf(`"${shortcut}"`) < 250, id);
  }
  assert.match(menu, /core\.settings\(\)\.pet_visible/);
  assert.match(menu, /core\.login_startup\.is_enabled\(\)/);
});
