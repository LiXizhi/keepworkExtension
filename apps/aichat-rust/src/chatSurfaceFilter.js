// Shared surface filter for KeepWork Chat across Desktop (Tauri / CEF),
// Android, and iOS clients. Removes all video, image-generation, and expert
// buttons, menus, shortcuts, modals, settings rows, and route entries while
// keeping chat, workspaces, second brain, and ordinary tools intact.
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
  const EMPTY_OVERFLOW_ATTR = 'data-kw-surface-empty';
  const EXCLUDED_SCENARIOS = new Set(['image', 'video', 'experts']);
  const EXCLUDED_ROUTE_KEYS = ['scenario', 'nav', 'tab'];
  const EXCLUDED_SETTINGS_IDS = ['gsDesktopMediaNotifications', 'gsMaxConcurrentImageGeneration'];
  const CONTENT_SELECTOR = '.chat-msg-bubble,.md-body,[contenteditable=true],.persona-message';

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

  const syncSurface = () => {
    mountStyle();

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
        'class', 'hidden', 'href',
        'data-nav', 'data-experience-nav', 'data-experience-pane',
        'data-context-add', 'data-session-add', 'data-expert-shortcut',
        'data-recent-scenario', 'data-space-conv-sc', 'data-scenario',
        'data-history-item', 'data-session-skill-tab', 'data-session-setting',
      ],
    });
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', syncSurface, { once: true });
  } else {
    syncSurface();
  }
})();
