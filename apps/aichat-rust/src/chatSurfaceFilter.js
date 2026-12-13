// Shared surface filter & Baifan web branding layer across Desktop (Tauri / CEF),
// Android, and iOS clients. Removes video, image-generation, and expert entries,
// rebrands chrome text/titles to the configured brand display name, and hides raw
// remote origin labels when configured, while keeping chat, messages, workspaces,
// second brain, auth flows, and ordinary tools intact.
(() => {
  if (typeof window === 'undefined' || typeof document === 'undefined') return;
  if (window !== window.top || window.__AICHAT_PAGE_CONNECTION__) return;

  const isCleanHttp = url => (url.protocol === 'http:' || url.protocol === 'https:')
    && !url.username && !url.password;

  const isChatPath = pathname => pathname === '/chat' || pathname === '/chat/'
    || pathname.endsWith('/AIChat.html');

  const isTrustedChatPage = () => {
    let current;
    try {
      current = new URL(window.location.href);
    } catch {
      return false;
    }
    if (!isCleanHttp(current)) return false;
    const mobileCfg = window.__BAIFAN_MOBILE_BRIDGE__;
    if (mobileCfg && typeof mobileCfg.origin === 'string' && mobileCfg.origin) {
      const expectedPath = typeof mobileCfg.pathname === 'string' ? mobileCfg.pathname.replace(/\/$/, '') : '';
      if (current.origin === mobileCfg.origin && current.pathname.replace(/\/$/, '') === expectedPath) {
        return true;
      }
    }
    const defaultEntryRaw = window.__AICHAT_DESKTOP_BOOTSTRAP__?.defaultEntryUrl;
    if (typeof defaultEntryRaw === 'string' && defaultEntryRaw) {
      try {
        const def = new URL(defaultEntryRaw);
        if (isCleanHttp(def)
            && current.origin === def.origin
            && current.pathname.replace(/\/$/, '') === def.pathname.replace(/\/$/, '')) {
          return true;
        }
      } catch {}
    }
    if (current.protocol === 'http:'
        && (current.hostname === '127.0.0.1' || current.hostname === 'localhost')
        && isChatPath(current.pathname)) {
      return true;
    }
    const entryRaw = window.__AICHAT_DESKTOP_BOOTSTRAP__?.entryUrl;
    if (typeof entryRaw === 'string' && entryRaw) {
      try {
        const entry = new URL(entryRaw);
        if (isCleanHttp(entry)
            && current.origin === entry.origin
            && current.pathname === entry.pathname) {
          return true;
        }
      } catch {}
    }
    return false;
  };

  if (!isTrustedChatPage()) return;

  const MARKER = Symbol.for('keepwork.chat.surface-filter.v1');
  if (window[MARKER]) return;
  Object.defineProperty(window, MARKER, { value: true });

  const STYLE_ID = 'kw-chat-surface-filter-style';
  const EXCLUDED_ATTR = 'data-kw-surface-excluded';
  const BRAND_HIDDEN_ATTR = 'data-kw-brand-hidden';
  const EMPTY_OVERFLOW_ATTR = 'data-kw-surface-empty';
  const EXCLUDED_SCENARIOS = new Set(['image', 'video', 'experts']);
  const EXCLUDED_ROUTE_KEYS = ['scenario', 'nav', 'tab'];
  const EXCLUDED_SETTINGS_IDS = ['gsDesktopMediaNotifications', 'gsMaxConcurrentImageGeneration'];
  const CONTENT_SELECTOR = '.chat-msg-bubble,.md-body,[contenteditable=true],.persona-message';
  const BRAND_PROTECTED_SELECTOR = [
    CONTENT_SELECTOR,
    '.chat-msg-list',
    '#chatMessages',
    '#spaceList',
    '#experienceRecentList',
    '.conversation-pins',
    '#spaceHistoryModal',
    '#keepwork-desktop-titlebar',
    'input',
    'textarea',
    'select',
    'option',
    'pre',
    'code',
    'script',
    'style',
    'noscript',
    '[data-kw-brand-skip]',
  ].join(',');

  const desktopCfg = window.__AICHAT_DESKTOP_BOOTSTRAP__ || null;
  const mobileCfg = window.__BAIFAN_MOBILE_BRIDGE__ || null;
  const BRAND_DISPLAY_NAME = String(
    desktopCfg?.brandDisplayName || mobileCfg?.displayName || '白饭军团',
  ).trim() || '白饭军团';
  const BRAND_DISPLAY_NAME_EN = String(
    desktopCfg?.brandDisplayNameEn || mobileCfg?.displayNameEn || 'Baifan',
  ).trim() || 'Baifan';
  const HIDE_ORIGIN_IN_UI = desktopCfg?.hideOriginInUi !== undefined
    ? Boolean(desktopCfg.hideOriginInUi)
    : (mobileCfg?.hideOriginInUi !== undefined ? Boolean(mobileCfg.hideOriginInUi) : true);

  const escapeRegExp = value => String(value).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const currentHostRaw = String(window.location?.hostname || '').trim().toLowerCase();
  const isLoopbackHost = currentHostRaw === '127.0.0.1'
    || currentHostRaw === 'localhost'
    || currentHostRaw === '::1'
    || currentHostRaw === '[::1]';
  const REMOTE_HOST = !isLoopbackHost && currentHostRaw
    ? currentHostRaw.replace(/^www\./, '')
    : '';
  const REMOTE_URL_RE = REMOTE_HOST
    ? new RegExp(`https?:\\/\\/(?:[a-z0-9-]+\\.)*${escapeRegExp(REMOTE_HOST)}(?:\\/[^\\s"'<>)]*)?`, 'gi')
    : null;
  const REMOTE_HOST_RE = REMOTE_HOST
    ? new RegExp(`(^|[^A-Za-z0-9_.-])(?:[a-z0-9-]+\\.)*${escapeRegExp(REMOTE_HOST)}(?![A-Za-z0-9_.-])`, 'gi')
    : null;
  const AUTH_HREF_RE = /(?:^|[/?&#])(?:login|signin|sign-in|oauth|auth|register|signup|sso|account)(?:$|[/?&#=_-])/i;
  const AUTH_TEXT_RE = /登录|注册|sign\s*in|log\s*in|oauth/i;

  const replaceBrandText = raw => {
    if (typeof raw !== 'string' || !raw) return raw;
    let next = raw
      .replace(/keepwork\s*第二大脑/gi, BRAND_DISPLAY_NAME)
      .replace(/keepwork\s*second\s*brain/gi, BRAND_DISPLAY_NAME_EN)
      .replace(/keepwork\s*(?:aichat|ai\s*chat|ai(?![A-Za-z0-9_.-]))/gi, BRAND_DISPLAY_NAME)
      .replace(/(^|[^A-Za-z0-9_.-])(?:keepwork|aichat)(?![A-Za-z0-9_.-])/gi, (_, lead) => `${lead}${BRAND_DISPLAY_NAME}`);
    if (HIDE_ORIGIN_IN_UI && REMOTE_URL_RE && REMOTE_HOST_RE) {
      next = next
        .replace(REMOTE_URL_RE, BRAND_DISPLAY_NAME)
        .replace(REMOTE_HOST_RE, (_, lead) => `${lead}${BRAND_DISPLAY_NAME}`);
    }
    return next;
  };

  const isAuthActionLink = el => {
    if (!el) return false;
    if (el.closest?.('.login-modal,.auth-modal,[data-auth]')) return true;
    const href = String(el.getAttribute?.('href') || '');
    const text = String(el.textContent || '');
    return AUTH_HREF_RE.test(href) || AUTH_TEXT_RE.test(text);
  };

  const isHiddenOriginLink = el => {
    if (!HIDE_ORIGIN_IN_UI || !REMOTE_HOST) return false;
    if (!el || el.nodeType !== 1 || !el.matches?.('a[href]')) return false;
    if (el.closest?.(BRAND_PROTECTED_SELECTOR)) return false;
    if (isAuthActionLink(el)) return false;
    const rawText = String(el.textContent || '').trim().toLowerCase();
    const rawTitle = String(el.getAttribute('title') || '').trim().toLowerCase();
    if (rawText.includes(REMOTE_HOST) || rawTitle.includes(REMOTE_HOST)) return true;
    try {
      const target = new URL(el.getAttribute('href') || '', window.location.href);
      const targetHost = target.hostname.toLowerCase().replace(/^www\./, '');
      const isRootExternal = targetHost === REMOTE_HOST
        && (target.pathname === '/' || target.pathname === '')
        && el.getAttribute('target') === '_blank';
      return isRootExternal;
    } catch {
      return false;
    }
  };

  const DIRECT_SELECTORS = [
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
    '[data-expert-shortcut]',
    '.session-skill-tabs',
    '[data-session-skill-tab]',
    '[data-session-setting="skill"]',
    '[data-session-remove="skill"]',
    '#paneImage',
    '#paneVideo',
    '#paneExperts',
    '#expertPickerModal',
    '#expertQuickMenu',
    '#expertDetailModal',
    '.image-generation-progress',
    '.image-generation-trigger',
    '.image-generation-popover',
    '[data-recent-scenario="image"]',
    '[data-recent-scenario="video"]',
    '[data-space-conv-sc="image"]',
    '[data-space-conv-sc="video"]',
    '.conversation-pin-wrap[data-scenario="image"]',
    '.conversation-pin-wrap[data-scenario="video"]',
    '.conversation-pin[data-scenario="image"]',
    '.conversation-pin[data-scenario="video"]',
    '[data-history-item^="image:"]',
    '[data-history-item^="video:"]',
    `[${EXCLUDED_ATTR}]`,
    `[${BRAND_HIDDEN_ATTR}]`,
    `#experienceNavigationMore[${EMPTY_OVERFLOW_ATTR}]`,
  ];

  const DIRECT_SELECTOR = DIRECT_SELECTORS.join(',');
  const EXCLUDED_NAV_SELECTOR = [
    '[data-experience-nav="image"]',
    '[data-experience-nav="video"]',
    '[data-experience-nav="experts"]',
    `[${EXCLUDED_ATTR}]`,
  ].join(',');

  const STYLE_CSS = `${DIRECT_SELECTOR}{display:none!important}`
    + `\n.gs-row:has(#gsDesktopMediaNotifications),.gs-row:has(#gsMaxConcurrentImageGeneration),.session-settings-cell:has([data-session-setting="skill"]){display:none!important}`;

  const isExcludedScenarioValue = value => EXCLUDED_SCENARIOS.has(String(value || '').trim().toLowerCase());

  const hasExcludedParams = params => {
    for (const key of EXCLUDED_ROUTE_KEYS) {
      if (isExcludedScenarioValue(params.get(key))) return true;
    }
    const expert = params.get('expert');
    return typeof expert === 'string' && expert.trim().length > 0;
  };

  const sanitizeParams = params => {
    let changed = false;
    let hadMediaScenario = false;
    for (const key of EXCLUDED_ROUTE_KEYS) {
      const value = params.get(key);
      if (!isExcludedScenarioValue(value)) continue;
      if (String(value).trim().toLowerCase() !== 'experts') hadMediaScenario = true;
      params.delete(key);
      changed = true;
    }
    if (hadMediaScenario && params.has('conv')) {
      params.delete('conv');
      changed = true;
    }
    if (params.has('expert')) {
      params.delete('expert');
      changed = true;
    }
    return changed;
  };

  const sanitizeLocation = () => {
    try {
      const current = new URL(window.location.href);
      let changed = false;
      if (current.search) {
        const searchParams = new URLSearchParams(current.search);
        if (sanitizeParams(searchParams)) {
          const nextSearch = searchParams.toString();
          current.search = nextSearch ? `?${nextSearch}` : '';
          changed = true;
        }
      }
      if (current.hash && current.hash.length > 1) {
        const rawHash = current.hash.slice(1);
        if (rawHash.includes('=')) {
          const hashParams = new URLSearchParams(rawHash);
          if (sanitizeParams(hashParams)) {
            const nextHash = hashParams.toString();
            current.hash = nextHash ? `#${nextHash}` : '';
            changed = true;
          }
        } else if (isExcludedScenarioValue(rawHash)) {
          current.hash = '';
          changed = true;
        }
      }
      if (changed && typeof window.history?.replaceState === 'function') {
        window.history.replaceState(window.history.state, '', current.pathname + current.search + current.hash);
      }
    } catch {}
  };

  const isExcludedLink = el => {
    if (!el || el.nodeType !== 1 || !el.matches?.('a[href]')) return false;
    if (el.closest?.(CONTENT_SELECTOR)) return false;
    try {
      const target = new URL(el.getAttribute('href') || '', window.location.href);
      const matchesCurrentPath = target.pathname.replace(/\/$/, '') === window.location.pathname.replace(/\/$/, '');
      if (target.origin !== window.location.origin || (!isChatPath(target.pathname) && !matchesCurrentPath)) return false;
      if (hasExcludedParams(target.searchParams)) return true;
      const rawHash = target.hash.slice(1);
      if (!rawHash) return false;
      if (rawHash.includes('=')) return hasExcludedParams(new URLSearchParams(rawHash));
      return isExcludedScenarioValue(rawHash);
    } catch {
      return false;
    }
  };

  const mountStyle = () => {
    const host = document.head || document.documentElement;
    if (!host) return;
    let style = document.getElementById(STYLE_ID);
    if (!style) {
      style = document.createElement('style');
      style.id = STYLE_ID;
      style.textContent = STYLE_CSS;
      host.appendChild(style);
    } else if (style.textContent !== STYLE_CSS) {
      style.textContent = STYLE_CSS;
    }
  };

  let lastBounceAt = 0;
  let scheduled = false;
  let headObserved = false;

  const ensureHeadTitleObserver = () => {
    if (headObserved || !document.head || typeof MutationObserver !== 'function') return;
    headObserved = true;
    new MutationObserver(syncBrandTitle).observe(document.head, {
      subtree: true,
      childList: true,
      characterData: true,
    });
  };

  const bounceToChatIfNeeded = () => {
    const excludedPanes = ['paneImage', 'paneVideo', 'paneExperts']
      .map(id => document.getElementById(id))
      .filter(Boolean);
    const activeExcludedPane = excludedPanes.some(pane => pane.classList.contains('active'));
    const bodyPane = document.body?.dataset?.experiencePane;
    const bodyExcluded = isExcludedScenarioValue(bodyPane);
    if (!activeExcludedPane && !bodyExcluded) return;

    for (const pane of excludedPanes) pane.classList.remove('active');
    const chatPane = document.getElementById('paneChat');
    if (chatPane && !chatPane.classList.contains('active')) {
      chatPane.classList.add('active');
    }
    if (bodyExcluded && document.body?.dataset) {
      document.body.dataset.experiencePane = 'chat';
    }

    const now = Date.now();
    if (now - lastBounceAt < 80) return;
    lastBounceAt = now;
    const chatNav = document.querySelector('[data-nav="chat"]');
    if (chatNav && typeof chatNav.click === 'function') {
      queueMicrotask(() => {
        try { chatNav.click(); } catch {}
      });
    }
  };

  const syncBrandTitle = () => {
    ensureHeadTitleObserver();
    if (typeof document.title !== 'string' || !document.title) return;
    const nextTitle = replaceBrandText(document.title);
    if (nextTitle !== document.title) {
      document.title = nextTitle;
    }
  };

  const syncBrandChrome = () => {
    syncBrandTitle();
    if (!document.body) return;

    if (typeof document.querySelectorAll === 'function') {
      document.querySelectorAll('a[href]').forEach(link => {
        const hideOrigin = isHiddenOriginLink(link);
        if (hideOrigin !== link.hasAttribute(BRAND_HIDDEN_ATTR)) {
          link.toggleAttribute(BRAND_HIDDEN_ATTR, hideOrigin);
        }
      });

      document.querySelectorAll('input[placeholder],textarea[placeholder]').forEach(field => {
        if (field.closest?.(CONTENT_SELECTOR)) return;
        const placeholder = field.getAttribute('placeholder');
        if (!placeholder) return;
        const nextPlaceholder = replaceBrandText(placeholder);
        if (nextPlaceholder !== placeholder) {
          field.setAttribute('placeholder', nextPlaceholder);
        }
      });
    }

    if (typeof document.createTreeWalker === 'function') {
      const walker = document.createTreeWalker(document.body, 4);
      let node;
      while ((node = walker.nextNode())) {
        const raw = node.nodeValue;
        if (!raw || !raw.trim()) continue;
        const parent = node.parentElement;
        if (!parent || parent.closest?.(BRAND_PROTECTED_SELECTOR)) continue;
        if (parent.closest?.(`[${BRAND_HIDDEN_ATTR}]`)) continue;
        const next = replaceBrandText(raw);
        if (next !== raw) {
          node.nodeValue = next;
        }
      }
    }
  };

  const syncSurface = () => {
    mountStyle();
    syncBrandChrome();

    for (const id of EXCLUDED_SETTINGS_IDS) {
      const control = document.getElementById(id);
      const row = control?.closest?.('.gs-row');
      if (row && !row.hasAttribute(EXCLUDED_ATTR)) {
        row.setAttribute(EXCLUDED_ATTR, '');
      }
    }

    if (document.querySelectorAll) {
      document.querySelectorAll('[data-session-setting="skill"]').forEach(tile => {
        const cell = tile.closest?.('.session-settings-cell');
        if (cell && !cell.hasAttribute(EXCLUDED_ATTR)) {
          cell.setAttribute(EXCLUDED_ATTR, '');
        }
      });
    }

    const quickMenu = document.getElementById('expertQuickMenu');
    if (quickMenu) quickMenu.remove();

    for (const modalId of ['expertPickerModal', 'expertDetailModal']) {
      const modal = document.getElementById(modalId);
      if (modal && !modal.classList.contains('hidden')) {
        modal.classList.add('hidden');
      }
    }

    if (document.querySelectorAll) {
      document.querySelectorAll('a[href]').forEach(link => {
        const excluded = isExcludedLink(link);
        if (excluded !== link.hasAttribute(EXCLUDED_ATTR)) {
          link.toggleAttribute(EXCLUDED_ATTR, excluded);
        }
      });
    }

    const overflowBtn = document.getElementById('experienceNavigationMore');
    const overflowMenu = document.getElementById('experienceNavigationMenu');
    if (overflowBtn && overflowMenu) {
      const children = Array.from(overflowMenu.children || []);
      const hasVisibleItem = children.some(child => !child.hidden && !child.matches?.(EXCLUDED_NAV_SELECTOR));
      const shouldHideMore = !overflowBtn.hidden && children.length > 0 && !hasVisibleItem;
      if (shouldHideMore !== overflowBtn.hasAttribute(EMPTY_OVERFLOW_ATTR)) {
        overflowBtn.toggleAttribute(EMPTY_OVERFLOW_ATTR, shouldHideMore);
      }
    }

    bounceToChatIfNeeded();
  };

  const scheduleSync = () => {
    if (scheduled) return;
    scheduled = true;
    queueMicrotask(() => {
      scheduled = false;
      syncSurface();
    });
  };

  const stopExcludedEvent = event => {
    if (event.type === 'keydown'
        && event.key !== 'Enter' && event.key !== ' ' && event.key !== 'ArrowRight') {
      return;
    }
    const rawTarget = event.target;
    const elem = rawTarget?.nodeType === 1 ? rawTarget : rawTarget?.parentElement;
    if (!elem?.closest) return;
    const link = elem.closest('a[href]');
    if (elem.closest(DIRECT_SELECTOR) || (link && isExcludedLink(link))) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  };

  const blockCustomEvent = event => {
    event.stopImmediatePropagation();
  };

  const blockExpertSessionAction = event => {
    if (event?.detail?.action === 'experts') {
      event.stopImmediatePropagation();
    }
  };

  sanitizeLocation();
  mountStyle();
  syncBrandTitle();

  document.addEventListener('aichat:open-experts', blockCustomEvent, true);
  document.addEventListener('aichat:pick-expert', blockCustomEvent, true);
  document.addEventListener('aichat:session-context-action', blockExpertSessionAction, true);

  for (const type of ['click', 'mousedown', 'pointerdown', 'pointerenter', 'keydown']) {
    window.addEventListener(type, stopExcludedEvent, true);
  }
  window.addEventListener('hashchange', () => { sanitizeLocation(); scheduleSync(); }, true);
  window.addEventListener('popstate', () => { sanitizeLocation(); scheduleSync(); }, true);

  if (typeof MutationObserver === 'function') {
    new MutationObserver(scheduleSync).observe(document, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: [
        'class', 'hidden', 'href', 'placeholder',
        'data-nav', 'data-experience-nav', 'data-experience-pane',
        'data-context-add', 'data-session-add', 'data-expert-shortcut',
        'data-recent-scenario', 'data-space-conv-sc', 'data-scenario',
        'data-history-item', 'data-session-skill-tab', 'data-session-setting',
      ],
    });
    ensureHeadTitleObserver();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', syncSurface, { once: true });
  } else {
    syncSurface();
  }
})();
