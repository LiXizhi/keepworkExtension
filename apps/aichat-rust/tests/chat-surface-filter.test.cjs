const test = require('node:test');
const assert = require('node:assert/strict');
const { execFile } = require('node:child_process');
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const vm = require('node:vm');
const { promisify } = require('node:util');

const execute = promisify(execFile);
const appRoot = path.resolve(__dirname, '..');
const repoRoot = path.resolve(appRoot, '..', '..');
const { loadBrandConfig } = require('../../../scripts/lib/brand-config.cjs');
const brand = loadBrandConfig();
const BRAND_CHAT = brand.web.chatEntryUrl;
const BRAND_CHAT_PATH = new URL(BRAND_CHAT).pathname;
const BRAND_CHAT_NO_SLASH = BRAND_CHAT.replace(/\/$/, '');
const filterSource = fs.readFileSync(path.join(appRoot, 'src/chatSurfaceFilter.js'), 'utf8');

test('all three platforms (Desktop Tauri/CEF, Android, iOS) bundle and inject chatSurfaceFilter.js', () => {
  const desktopBridge = fs.readFileSync(path.join(appRoot, 'src-tauri/src/bridge.rs'), 'utf8');
  assert.match(desktopBridge, /include_str!\("\.\.\/\.\.\/src\/chatSurfaceFilter\.js"\)/);

  const cefCmake = fs.readFileSync(path.join(appRoot, 'windows/cef-host/CMakeLists.txt'), 'utf8');
  const cefMain = fs.readFileSync(path.join(appRoot, 'windows/cef-host/main.cpp'), 'utf8');
  const cefTemplate = fs.readFileSync(path.join(appRoot, 'windows/cef-host/surface_filter_script.h.in'), 'utf8');
  assert.match(cefCmake, /chatSurfaceFilter\.js/);
  assert.match(cefCmake, /surface_filter_script\.h\.in/);
  assert.match(cefTemplate, /kChatSurfaceFilterScript/);
  assert.match(cefMain, /#include "surface_filter_script\.h"/);
  assert.match(cefMain, /kChatSurfaceFilterScript/);

  const androidGradle = fs.readFileSync(path.join(repoRoot, 'apps/ai-pet-android/cloud/build.gradle.kts'), 'utf8');
  const androidBridge = fs.readFileSync(
    path.join(repoRoot, 'apps/ai-pet-android/cloud/src/main/java/com/keepwork/mobile/ChatWorkspaceBridge.java'),
    'utf8',
  );
  assert.match(androidGradle, /chatSurfaceFilter\.js/);
  assert.match(androidBridge, /asset\(context,"chatSurfaceFilter\.js"\)/);
  assert.match(androidBridge, /\+surfaceFilter\+"\\n"/);

  const iosProj = fs.readFileSync(
    path.join(repoRoot, 'apps/ai-pet-ios/AIPetDevelopment.xcodeproj/project.pbxproj'),
    'utf8',
  );
  const iosChat = fs.readFileSync(path.join(repoRoot, 'apps/ai-pet-ios/App/ExtensionChat.swift'), 'utf8');
  assert.match(iosProj, /chatSurfaceFilter\.js/);
  assert.match(iosChat, /forResource:\s*"chatSurfaceFilter"/);
  assert.match(iosChat, /WKUserScript\(source:\s*surfaceFilterScript,\s*injectionTime:\s*\.atDocumentStart,\s*forMainFrameOnly:\s*true\)/);
});

function runInMinimalVm(url, { subframe = false, recovery = false, bootstrapEntry, title = '' } = {}) {
  const styles = [];
  const docListeners = new Map();
  const winListeners = new Map();
  const replacedUrls = [];
  const document = {
    title,
    readyState: 'loading',
    head: { appendChild(el) { styles.push(el); } },
    documentElement: { appendChild(el) { styles.push(el); } },
    getElementById(id) { return styles.find(s => s.id === id) || null; },
    createElement(tag) { return { tagName: tag.toUpperCase(), id: '', textContent: '' }; },
    addEventListener(type, fn, capture) {
      docListeners.set(type, [...(docListeners.get(type) || []), { fn, capture }]);
    },
  };
  const context = {
    URL,
    URLSearchParams,
    Symbol,
    Set,
    Array,
    Date,
    Object,
    String,
    queueMicrotask,
    document,
    location: new URL(url),
    history: {
      state: { k: 1 },
      replaceState(_state, _title, nextUrl) { replacedUrls.push(nextUrl); },
    },
    addEventListener(type, fn, capture) {
      winListeners.set(type, [...(winListeners.get(type) || []), { fn, capture }]);
    },
  };
  context.window = context;
  context.top = subframe ? {} : context;
  if (recovery) context.__AICHAT_PAGE_CONNECTION__ = {};
  context.__AICHAT_DESKTOP_BOOTSTRAP__ = {
    defaultEntryUrl: BRAND_CHAT,
    brandDisplayName: brand.brand.displayName,
    brandDisplayNameEn: brand.brand.displayNameEn,
    hideOriginInUi: brand.brand.hideOriginInUi,
    ...(bootstrapEntry ? { entryUrl: bootstrapEntry } : {}),
  };

  vm.runInNewContext(filterSource, context);
  return { context, styles, docListeners, winListeners, replacedUrls };
}

test('skips subframes, untrusted origins, non-chat paths, and recovery page', () => {
  for (const [url, opts] of [
    ['https://keepwork.com/chat', { subframe: true }],
    ['https://keepwork.com/chat', { recovery: true }],
    ['https://keepwork.com/docs', {}],
    ['https://example.org/chat', {}],
    ['http://keepwork.com/chat', {}],
    ['https://user:pass@keepwork.com/chat', {}],
  ]) {
    const { styles, docListeners, winListeners, replacedUrls } = runInMinimalVm(url, opts);
    assert.equal(styles.length, 0, `must not mount style for ${url} ${JSON.stringify(opts)}`);
    assert.equal(docListeners.size, 0);
    assert.equal(winListeners.size, 0);
    assert.equal(replacedUrls.length, 0);
  }
});

test('activates idempotently on trusted chat URLs and sanitizes excluded route params', () => {
  const cases = [
    [`${BRAND_CHAT_NO_SLASH}?scenario=video&draft=hi`, `${BRAND_CHAT_PATH}?draft=hi`],
    [`${BRAND_CHAT_NO_SLASH}?scenario=image&conv=img1`, BRAND_CHAT_PATH],
    [`${BRAND_CHAT_NO_SLASH}?nav=experts&expert=foo`, BRAND_CHAT_PATH],
    [`${BRAND_CHAT_NO_SLASH}#conv=vid9&scenario=video`, BRAND_CHAT_PATH],
    [`${BRAND_CHAT_NO_SLASH}/#experts`, BRAND_CHAT_PATH.endsWith('/') ? BRAND_CHAT_PATH : `${BRAND_CHAT_PATH}/`],
    ['http://127.0.0.1:3001/AIChat.html?tab=video&lang=zh-CN', '/AIChat.html?lang=zh-CN'],
  ];
  for (const [input, expected] of cases) {
    const { context, styles, docListeners, replacedUrls } = runInMinimalVm(input);
    assert.equal(styles.length, 1, `mounted style for ${input}`);
    assert.equal(styles[0].id, 'kw-chat-surface-filter-style');
    assert.deepEqual(replacedUrls, [expected], `sanitized ${input}`);
    assert.ok(docListeners.has('aichat:open-experts'));
    assert.ok(docListeners.has('aichat:pick-expert'));

    // Re-running must be a strict no-op (idempotent marker).
    vm.runInNewContext(filterSource, context);
    assert.equal(styles.length, 1);
  }

  // Ordinary chat parameters must stay untouched, while legacy document.title is rebranded.
  const normal = runInMinimalVm(`${BRAND_CHAT_NO_SLASH}?draft=hello#conv=abc&scenario=chat`, {
    title: 'KeepWork 第二大脑',
  });
  assert.equal(normal.styles.length, 1);
  assert.deepEqual(normal.replacedUrls, []);
  assert.equal(normal.context.document.title, brand.brand.displayName);

  const prefixed = runInMinimalVm(`${BRAND_CHAT_NO_SLASH}`, {
    title: '周报总结 - KeepWork AIChat',
  });
  assert.equal(prefixed.context.document.title, `周报总结 - ${brand.brand.displayName}`);
});

function webKitFixtureCheck() {
  return (async () => {
    const check = (cond, msg) => { if (!cond) throw new Error(msg); };
    const hidden = selector => {
      const el = document.querySelector(selector);
      check(el, `missing element for ${selector}`);
      return getComputedStyle(el).display === 'none';
    };
    const visible = selector => {
      const el = document.querySelector(selector);
      check(el, `missing element for ${selector}`);
      return getComputedStyle(el).display !== 'none';
    };
    const tick = () => new Promise(resolve => setTimeout(resolve, 25));

    // Register page-level listeners AFTER document_start filter.
    let openExpertsCalls = 0;
    let pickExpertCalls = 0;
    let sessionExpertCalls = 0;
    let sessionWorkspaceCalls = 0;
    let chatNavClicks = 0;
    let blockedButtonClicks = 0;
    document.addEventListener('aichat:open-experts', () => { openExpertsCalls += 1; });
    document.addEventListener('aichat:pick-expert', () => { pickExpertCalls += 1; });
    document.addEventListener('aichat:session-context-action', e => {
      if (e.detail?.action === 'experts') sessionExpertCalls += 1;
      if (e.detail?.action === 'workspace') sessionWorkspaceCalls += 1;
    });

    document.body.innerHTML = `
      <aside id="sidebar">
        <nav class="side-nav side-nav-primary">
          <div class="side-scenario-tabs" role="tablist">
            <button class="side-scenario-tab active" data-nav="chat" type="button">对话</button>
            <button class="side-scenario-tab" data-nav="image" type="button">图片</button>
            <button class="side-scenario-tab" data-nav="video" type="button">视频</button>
          </div>
        </nav>
        <div id="spaceList">
          <div class="space-conv-item" data-space-conv="c1" data-space-conv-sc="chat">普通聊天</div>
          <div class="space-conv-item" data-space-conv="i1" data-space-conv-sc="image">图片会话</div>
          <div class="space-conv-item" data-space-conv="v1" data-space-conv-sc="video">视频会话</div>
        </div>
        <div id="experienceRecentList">
          <div class="experience-recent-row" data-recent-scenario="chat" data-id="c1">最近聊天</div>
          <div class="experience-recent-row" data-recent-scenario="image" data-id="i1">最近生图</div>
          <div class="experience-recent-row" data-recent-scenario="video" data-id="v1">最近视频</div>
        </div>
        <div class="conversation-pins">
          <div class="conversation-pin-wrap" data-scenario="chat"><button class="conversation-pin" data-scenario="chat">置顶聊天</button></div>
          <div class="conversation-pin-wrap" data-scenario="image"><button class="conversation-pin" data-scenario="image">置顶图片</button></div>
          <div class="conversation-pin-wrap" data-scenario="video"><button class="conversation-pin" data-scenario="video">置顶视频</button></div>
        </div>
        <nav class="side-nav side-nav-secondary">
          <button class="side-nav-item" type="button" data-nav="experts">专家</button>
          <button class="side-nav-item" type="button" data-nav="projects">空间管理</button>
          <button class="side-nav-item" type="button" data-nav="tools">工具</button>
        </nav>
      </aside>

      <nav id="experienceNavigation" class="experience-navigation">
        <div class="experience-navigation-main">
          <button type="button" data-experience-nav="chat">对话</button>
          <button type="button" data-experience-nav="projects">空间管理</button>
          <button type="button" data-experience-nav="image">图片</button>
          <button type="button" data-experience-nav="video">视频</button>
          <button type="button" data-experience-nav="brain">第二大脑</button>
          <button type="button" data-experience-nav="experts">专家</button>
          <button type="button" data-experience-nav="tools">工具</button>
          <button id="experienceNavigationMore" type="button">更多</button>
        </div>
        <div class="experience-navigation-footer">
          <button type="button" data-experience-nav="settings">设置</button>
        </div>
        <div id="experienceNavigationMenu"></div>
      </nav>

      <header id="topbar">
        <span id="brandLogoText">KeepWork 第二大脑</span>
        <span id="brandSubText">欢迎使用 KeepWork AIChat</span>
        <button id="experienceSkillBtn" type="button">切换技能</button>
        <div class="session-skill-tabs">
          <button type="button" data-session-skill-tab="local-keepwork-web-dev">技能标签</button>
        </div>
        <span class="todo-progress image-generation-progress">
          <button class="image-generation-trigger" type="button">图片(1)</button>
          <div class="image-generation-popover">图片任务</div>
        </span>
      </header>

      <main>
        <section class="scenario-pane active" id="paneChat">
          <div class="chat-empty">
            <div class="chat-suggest-chips chat-expert-row">
              <button type="button" class="chat-suggest-chip" data-expert-shortcut="local-keepwork-web-dev">产品官网生成</button>
            </div>
          </div>
          <div class="chat-msg-bubble">
            <p id="msgBrandText">KeepWork AIChat 原文消息必须完整保留（keepwork.com）</p>
            <a id="msgVideoLink" href="?scenario=video">消息里的链接保留</a>
          </div>
          <a id="chromeVideoLink" href="?scenario=video">外部视频入口</a>
          <a id="chromeRawOriginLink" href="https://keepwork.com/" target="_blank">keepwork.com</a>
          <a id="chromeLoginLink" href="https://keepwork.com/login">登录 KeepWork 账号</a>
          <div class="composer">
            <textarea id="chatInput" placeholder="向 KeepWork AIChat 提问…"></textarea>
            <div id="chatContextAddMenu">
              <button data-context-add="workspace" type="button">工作空间</button>
              <button data-context-add="experts" type="button">专家</button>
              <button data-context-add="tools" type="button">工具</button>
            </div>
            <div id="sessionAddMenu">
              <button data-session-add="file" type="button">文件</button>
              <button data-session-add="experts" type="button">专家</button>
              <button data-session-add="tools" type="button">工具</button>
              <button data-session-add="terminal" type="button">终端</button>
            </div>
            <button id="chatExpertBtn" type="button"><span id="chatExpertLabel">选择专家</span><span id="chatExpertClearBtn">×</span></button>
          </div>
        </section>
        <section class="scenario-pane" id="paneImage">Image pane</section>
        <section class="scenario-pane" id="paneVideo">Video pane</section>
        <section class="scenario-pane" id="paneExperts">Experts pane</section>
        <section class="scenario-pane" id="paneTools">
          <div class="expert-card project-card tool-card" data-tool="calendar">日历工具</div>
        </section>
        <section class="scenario-pane" id="paneProjects">Projects pane</section>
      </main>

      <div id="spaceHistoryModal">
        <div data-history-item="chat:c1">聊天历史</div>
        <div data-history-item="image:i1">图片历史</div>
        <div data-history-item="video:v1">视频历史</div>
      </div>

      <div id="globalSettingsModal">
        <div id="gsRowSubAgent" class="gs-row"><input id="gsAutoApproveSubAgent" type="checkbox"></div>
        <div id="gsRowMediaNotify" class="gs-row"><input id="gsDesktopMediaNotifications" type="checkbox"></div>
        <div id="gsRowMaxImage" class="gs-row"><input id="gsMaxConcurrentImageGeneration" type="number" value="2"></div>
      </div>

      <dialog id="sessionSettingsDialog" open>
        <div class="session-settings-grid">
          <div id="sessionSkillCell" class="session-settings-cell">
            <button type="button" class="session-settings-tile" data-session-setting="skill">添加技能</button>
            <button type="button" class="session-settings-remove" data-session-remove="skill">×</button>
          </div>
          <div id="sessionWorkspaceCell" class="session-settings-cell">
            <button type="button" class="session-settings-tile" data-session-setting="workspace">工作空间</button>
          </div>
        </div>
      </dialog>

      <div id="expertPickerModal" class="space-modal-overlay expert-picker-overlay">专家选择弹窗</div>
      <div id="expertDetailModal" class="ws-modal-overlay">专家详情弹窗</div>
      <div id="toolPickerModal" class="space-modal-overlay expert-picker-overlay tool-picker-overlay">工具选择弹窗</div>
      <div id="toolQuickMenu" class="expert-quick-menu tool-quick-menu">工具快捷菜单</div>
    `;

    document.querySelector('[data-nav="chat"]').addEventListener('click', () => {
      chatNavClicks += 1;
      document.querySelectorAll('.scenario-pane').forEach(p => p.classList.remove('active'));
      document.getElementById('paneChat').classList.add('active');
    });

    for (const sel of [
      '[data-nav="image"]',
      '[data-nav="video"]',
      '[data-nav="experts"]',
      '[data-experience-nav="image"]',
      '[data-experience-nav="video"]',
      '[data-experience-nav="experts"]',
      '#experienceSkillBtn',
      '#chatExpertBtn',
      '[data-context-add="experts"]',
      '[data-session-add="experts"]',
      '[data-expert-shortcut="local-keepwork-web-dev"]',
      '#chromeVideoLink',
    ]) {
      document.querySelector(sel).addEventListener('click', () => { blockedButtonClicks += 1; });
    }

    await tick();

    // 1. All video / image / expert buttons, tabs, shortcuts, panes, modals, history rows, settings rows are hidden.
    for (const sel of [
      '[data-nav="image"]',
      '[data-nav="video"]',
      '[data-nav="experts"]',
      '[data-experience-nav="image"]',
      '[data-experience-nav="video"]',
      '[data-experience-nav="experts"]',
      '#experienceSkillBtn',
      '#chatExpertBtn',
      '[data-context-add="experts"]',
      '[data-session-add="experts"]',
      '.chat-expert-row',
      '[data-expert-shortcut="local-keepwork-web-dev"]',
      '.session-skill-tabs',
      '[data-session-skill-tab="local-keepwork-web-dev"]',
      '#paneImage',
      '#paneVideo',
      '#paneExperts',
      '#expertPickerModal',
      '#expertDetailModal',
      '.image-generation-progress',
      '[data-space-conv-sc="image"]',
      '[data-space-conv-sc="video"]',
      '[data-recent-scenario="image"]',
      '[data-recent-scenario="video"]',
      '.conversation-pin-wrap[data-scenario="image"]',
      '.conversation-pin-wrap[data-scenario="video"]',
      '[data-history-item="image:i1"]',
      '[data-history-item="video:v1"]',
      '#gsRowMediaNotify',
      '#gsRowMaxImage',
      '#sessionSkillCell',
      '[data-session-setting="skill"]',
      '#chromeVideoLink',
    ]) {
      check(hidden(sel), `expected hidden: ${sel}`);
    }

    // 2. Chat, workspaces, second brain, tools (including shared .expert-card / .expert-picker-overlay classes), and chat message links remain visible.
    for (const sel of [
      '[data-nav="chat"]',
      '[data-nav="projects"]',
      '[data-nav="tools"]',
      '[data-experience-nav="chat"]',
      '[data-experience-nav="projects"]',
      '[data-experience-nav="brain"]',
      '[data-experience-nav="tools"]',
      '[data-experience-nav="settings"]',
      '[data-context-add="workspace"]',
      '[data-context-add="tools"]',
      '[data-session-add="file"]',
      '[data-session-add="tools"]',
      '[data-session-add="terminal"]',
      '#paneChat',
      '#paneTools',
      '#paneTools [data-tool="calendar"]',
      '#toolPickerModal',
      '#toolQuickMenu',
      '[data-space-conv-sc="chat"]',
      '[data-recent-scenario="chat"]',
      '.conversation-pin-wrap[data-scenario="chat"]',
      '[data-history-item="chat:c1"]',
      '#gsRowSubAgent',
      '#sessionWorkspaceCell',
      '[data-session-setting="workspace"]',
      '#msgVideoLink',
    ]) {
      check(visible(sel), `expected visible: ${sel}`);
    }

    // 3. Direct clicks & custom events are blocked.
    for (const sel of [
      '[data-nav="video"]',
      '[data-nav="image"]',
      '[data-nav="experts"]',
      '#chatExpertBtn',
      '#experienceSkillBtn',
      '[data-context-add="experts"]',
      '[data-session-add="experts"]',
      '[data-expert-shortcut="local-keepwork-web-dev"]',
      '#chromeVideoLink',
    ]) {
      document.querySelector(sel).dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
    }
    check(blockedButtonClicks === 0, `expected 0 blocked clicks, got ${blockedButtonClicks}`);

    document.dispatchEvent(new CustomEvent('aichat:open-experts'));
    document.dispatchEvent(new CustomEvent('aichat:pick-expert'));
    document.dispatchEvent(new CustomEvent('aichat:session-context-action', { detail: { action: 'experts' } }));
    document.dispatchEvent(new CustomEvent('aichat:session-context-action', { detail: { action: 'workspace' } }));
    check(openExpertsCalls === 0 && pickExpertCalls === 0 && sessionExpertCalls === 0, 'custom expert events must be blocked');
    check(sessionWorkspaceCalls === 1, 'non-expert session context actions must still pass through');

    // 4. Dynamically inserted expertQuickMenu is removed; expertPickerModal re-hides.
    const quick = document.createElement('div');
    quick.id = 'expertQuickMenu';
    document.body.appendChild(quick);
    await tick();
    check(!document.getElementById('expertQuickMenu'), 'expertQuickMenu must be removed');
    check(document.getElementById('expertPickerModal').classList.contains('hidden'), 'expertPickerModal must stay hidden');

    // 5. Activating an excluded pane bounces back to #paneChat.
    document.getElementById('paneChat').classList.remove('active');
    document.getElementById('paneVideo').classList.add('active');
    document.body.dataset.experiencePane = 'video';
    await tick();
    check(!document.getElementById('paneVideo').classList.contains('active'), 'paneVideo must not remain active');
    check(document.getElementById('paneChat').classList.contains('active'), 'paneChat must become active again');
    check(document.body.dataset.experiencePane === 'chat', 'body experiencePane must reset to chat');
    check(chatNavClicks >= 1, 'chat nav should be clicked to resync app scenario');

    // 6. Simple mode overflow menu hides "..." when only excluded items overflow, and shows when a valid item overflows.
    const overflowMenu = document.getElementById('experienceNavigationMenu');
    const overflowMore = document.getElementById('experienceNavigationMore');
    overflowMenu.appendChild(document.querySelector('[data-experience-nav="video"]'));
    overflowMenu.appendChild(document.querySelector('[data-experience-nav="experts"]'));
    await tick();
    check(getComputedStyle(overflowMore).display === 'none', 'overflow button must hide when only excluded items overflow');

    overflowMenu.appendChild(document.querySelector('[data-experience-nav="tools"]'));
    await tick();
    check(getComputedStyle(overflowMore).display !== 'none', 'overflow button must show when tools item overflows');

    // 7. Web chat branding rewrites document.title, chrome copy, and composer placeholder,
    // hides raw origin links, keeps login links visible, and preserves user message content intact.
    check(document.title === '白饭军团 Fixture', `expected rebranded title, got ${document.title}`);
    document.title = 'KeepWork 第二大脑';
    await tick();
    check(document.title === '白饭军团', `expected dynamic title rebrand, got ${document.title}`);
    check(document.getElementById('brandLogoText').textContent === '白饭军团', 'header brand text must rebrand');
    check(document.getElementById('brandSubText').textContent === '欢迎使用 白饭军团', 'subtitle brand text must rebrand');
    check(document.getElementById('chatInput').getAttribute('placeholder') === '向 白饭军团 提问…', 'composer placeholder must rebrand');
    check(document.getElementById('msgBrandText').textContent === 'KeepWork AIChat 原文消息必须完整保留（keepwork.com）', 'message bubble text must never be mutated');
    check(hidden('#chromeRawOriginLink'), 'raw remote origin footer link must be hidden');
    check(visible('#chromeLoginLink'), 'login link must stay visible');
    check(document.getElementById('chromeLoginLink').textContent === '登录 白饭军团 账号', 'login link text should show new brand');

    return 'surface filter passed';
  })();
}

test('real WKWebView hides all video/image/expert entries while keeping chat, workspaces, and tools intact', {
  skip: process.platform !== 'darwin',
  timeout: 60000,
}, async () => {
  const dir = await fsp.mkdtemp(path.join(os.tmpdir(), 'keepwork-surface-filter-'));
  try {
    const fixtureObjC = `
#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

@interface SurfaceFilterRunner : NSObject <WKNavigationDelegate>
@property(nonatomic, copy) NSString *checkScript;
@end

@implementation SurfaceFilterRunner
- (void)webView:(WKWebView *)view didFinishNavigation:(WKNavigation *)navigation {
    [view callAsyncJavaScript:self.checkScript
                    arguments:nil
                      inFrame:nil
               inContentWorld:WKContentWorld.pageWorld
            completionHandler:^(id result, NSError *error) {
        if (error || ![result isEqual:@"surface filter passed"]) {
            fprintf(stderr, "FAILED: %s (result=%s)\\n",
                error.description.UTF8String ?: "assertion failed",
                [result description].UTF8String ?: "null");
            exit(1);
        }
        puts("surface filter passed");
        exit(0);
    }];
}
@end

int main(int argc, const char **argv) {
    @autoreleasepool {
        if (argc != 3) return 2;
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        [NSApp finishLaunching];
        NSString *filterSrc = [NSString stringWithContentsOfFile:@(argv[1]) encoding:NSUTF8StringEncoding error:NULL];
        NSString *checkSrc = [NSString stringWithContentsOfFile:@(argv[2]) encoding:NSUTF8StringEncoding error:NULL];
        if (!filterSrc || !checkSrc) return 3;
        WKWebViewConfiguration *config = [WKWebViewConfiguration new];
        config.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
        WKUserScript *userScript = [[WKUserScript alloc] initWithSource:filterSrc
                                                          injectionTime:WKUserScriptInjectionTimeAtDocumentStart
                                                       forMainFrameOnly:YES];
        [config.userContentController addUserScript:userScript];
        NSRect frame = NSMakeRect(0, 0, 1024, 768);
        WKWebView *view = [[WKWebView alloc] initWithFrame:frame configuration:config];
        NSWindow * __attribute__((objc_precise_lifetime)) window = [[NSWindow alloc]
            initWithContentRect:frame styleMask:NSWindowStyleMaskBorderless
            backing:NSBackingStoreBuffered defer:NO];
        window.contentView = view;
        SurfaceFilterRunner *runner = [SurfaceFilterRunner new];
        runner.checkScript = checkSrc;
        view.navigationDelegate = runner;
        [view loadHTMLString:@"<!doctype html><meta charset=utf-8><title>AIChat Fixture</title><body></body>"
                     baseURL:[NSURL URLWithString:@"${BRAND_CHAT}"]];
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 12 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            fputs("WKWebView surface filter fixture timed out\\n", stderr);
            exit(4);
        });
        [NSApp run];
    }
    return 0;
}
`;
    const objcPath = path.join(dir, 'fixture.m');
    const filterPath = path.join(dir, 'filter.js');
    const checkPath = path.join(dir, 'check.js');
    const binPath = path.join(dir, 'fixture');
    await fsp.writeFile(objcPath, fixtureObjC);
    await fsp.writeFile(
      filterPath,
      `window.__AICHAT_DESKTOP_BOOTSTRAP__ = ${JSON.stringify({
        defaultEntryUrl: BRAND_CHAT,
        brandDisplayName: brand.brand.displayName,
        brandDisplayNameEn: brand.brand.displayNameEn,
        hideOriginInUi: brand.brand.hideOriginInUi,
      })};\n` + filterSource,
    );
    await fsp.writeFile(checkPath, `return (${webKitFixtureCheck})();`);
    await execute('clang', [
      '-fobjc-arc', '-framework', 'AppKit', '-framework', 'WebKit',
      objcPath, '-o', binPath,
    ], { timeout: 45000 });
    const { stdout } = await execute(binPath, [filterPath, checkPath], { timeout: 14000 });
    assert.match(stdout, /surface filter passed/);
  } finally {
    await fsp.rm(dir, { recursive: true, force: true });
  }
});
