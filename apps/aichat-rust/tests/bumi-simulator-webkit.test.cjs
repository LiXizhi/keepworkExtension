const test = require("node:test");
const assert = require("node:assert/strict");
const { execFile, execFileSync } = require("node:child_process");
const { mkdtempSync, readFileSync, rmSync } = require("node:fs");
const { createServer } = require("node:http");
const { tmpdir } = require("node:os");
const path = require("node:path");
const { promisify } = require("node:util");
const run = promisify(execFile);

test("macOS WebKit renders the classroom offline and plays bundled audio on both desktop origins", {
  skip: process.platform !== "darwin",
}, async t => {
  const dir = mkdtempSync(path.join(tmpdir(), "keepwork-bumi-webkit-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const executable = path.join(dir, "simulator");
  const assets = path.join(__dirname, "../public");
  execFileSync("xcrun", [
    "swiftc", "-parse-as-library", "-module-cache-path", path.join(dir, "module-cache"),
    path.join(__dirname, "fixtures/bumi-simulator-webkit.swift"),
    "-o", executable, "-framework", "Cocoa", "-framework", "WebKit",
  ], { timeout: 45_000 });

  await t.test("packaged tauri://localhost", () => run(executable, [assets], { timeout: 15_000 }));
  await t.test("development loopback HTTP", async t => {
    const html = readFileSync(path.join(assets, "bumi-simulator.html"), "utf8");
    const localAssets = new Map([
      ["/bumi-classroom-scene.js", "text/javascript"],
      ["/bumi-sandbox.js", "text/javascript"],
      ["/bumi-course.css", "text/css"],
      ["/bumi-three-r128.min.js", "text/javascript"],
      ["/bumi-orbit-controls-r128.js", "text/javascript"],
      ["/bumi-simulator-frame.js", "text/javascript"],
      ["/bumi-simulator-frame.css", "text/css"],
      ["/bumi-greeting.mp3", "audio/mpeg"],
      ["/bumi-footstep.js", "text/javascript"],
    ]);
    for (const asset of localAssets.keys()) {
      assert.ok(html.includes(`http://127.0.0.1:1430${asset}`));
    }
    const requested = new Set();
    const server = createServer((request, response) => {
      requested.add(request.url);
      if (request.url === "/index.html") {
        response.setHeader("Content-Type", "text/html");
        return response.end(`<!doctype html><meta http-equiv="Content-Security-Policy" content="frame-src 'self'">
          <iframe sandbox="allow-scripts" src="/bumi-simulator.html" title="Classroom"></iframe>`);
      }
      if (request.url === "/bumi-simulator.html") {
        response.setHeader("Content-Type", "text/html; charset=utf-8");
        return response.end(html.replaceAll("http://127.0.0.1:1430/", `http://127.0.0.1:${server.address().port}/`));
      }
      if (localAssets.has(request.url)) {
        response.setHeader("Content-Type", localAssets.get(request.url));
        return response.end(readFileSync(path.join(assets, request.url.slice(1))));
      }
      response.writeHead(404).end();
    });
    t.after(() => server.close());
    await new Promise((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", resolve);
    });
    await run(executable, [assets, `http://127.0.0.1:${server.address().port}/index.html`], { timeout: 15_000 });
    for (const asset of localAssets.keys()) assert.ok(requested.has(asset));
  });
});
