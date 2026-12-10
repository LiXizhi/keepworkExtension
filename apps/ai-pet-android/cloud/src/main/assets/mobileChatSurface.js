(() => {
  if (document.getElementById('kw-mobile-chat-style')) return;
  const product = /paracraft|haqi|哈奇|帕拉卡/i;
  const hiddenIds = new Set();
  const hiddenNames = new Set();
  const direct = '#petBuddy,#chatEmptyPet,#petBuddyMenu,.pet-buddy-menu-overlay,.gs-pet-line,[data-pet-act="haqi"]';
  const keys = ['data-tool', 'data-open-tool', 'data-tool-id', 'data-skill', 'data-expert-shortcut',
    'data-open-id', 'data-open-url', 'data-package-id', 'data-package', 'data-mcp-tool', 'data-prompt-id', 'data-id', 'value'];
  // Some tools have generic labels and resolve to MagicHaqi URLs only in the release manifest.
  const indexed = new WeakSet();
  function indexManifests() {
    let changed = false;
    for (const manifest of window.__AICHAT_RELEASE_PROFILE__?.manifests || []) {
      if (!manifest?.contributes || indexed.has(manifest)) continue;
      indexed.add(manifest);
      for (const item of [...(manifest.contributes?.tools || []), ...(manifest.contributes?.skills || [])]) {
        if (![manifest.id, item.id, item.url].some(x => product.test(x || ''))) continue;
        for (const id of [item.id, manifest.id, ...(item.aliases || [])]) if (id) hiddenIds.add(id);
        if (item.name) hiddenNames.add(item.name);
        changed = true;
      }
    }
    return changed;
  }
  indexManifests();
  const style = document.createElement('style');
  style.id = 'kw-mobile-chat-style';
  style.textContent = `
    ${direct},[data-kw-mobile-excluded]{display:none!important}
    @media (orientation:portrait){
      html,body,#app,.app-shell {max-inline-size:100%; min-inline-size:0}
      .app-shell .main,.chat-main,.composer-wrap,.composer {min-inline-size:0;box-sizing:border-box}
      #paneChat .composer-wrap {padding:8px clamp(6px,2vw,14px)}
      #paneChat .composer {border-radius:16px}
      #chatInput {font-size:max(16px,1em);line-height:1.45;overflow-wrap:anywhere;max-height:24vh;overflow-y:auto}
      #chatSendBtn {min-width:44px;min-height:44px;border-radius:14px}
      .chat-msg-bubble {max-inline-size:100%;overflow-wrap:anywhere}
      .chat-msg-bubble pre {overflow-x:auto;max-inline-size:100%}
      .gs-panel {min-inline-size:0;overflow-y:auto}
    }`;
  (document.head || document.documentElement).append(style);
  const controls = ['button','a[href]','iframe[src]','option','[role=button]','[role=option]','[role=menuitem]',
    '[role=radio]','.expert-card','.suggest-item','.gs-row', ...keys.filter(k=>k!=='value').map(k=>'['+k+']')].join(',');
  const content = '.chat-msg-bubble,.md-body,[contenteditable=true],.conversation-row,.conversation-item';
  function excluded(el) {
    if (el.matches('a,iframe')) {
      try {
        const u = new URL(el.getAttribute('href') || el.getAttribute('src'), location.href);
        if (product.test(decodeURIComponent(u.hostname + u.pathname))) return true;
        for (const [key, value] of u.searchParams) {
          if (/^(tool|toolId|openTool|skill|skillId|expert|package|app|url|link|src|redirect|target)$/i.test(key)
              && (product.test(value) || hiddenIds.has(value))) return true;
        }
      } catch (_) {}
    }
    if (el.closest(content)) return false;
    if (keys.some(k => { const v=el.getAttribute(k);return v && (hiddenIds.has(v)||product.test(v)); })) return true;
    const labels = [el.getAttribute('title'),el.getAttribute('aria-label'),el.getAttribute('data-i18n')];
    if (!el.matches('iframe') && el.textContent.length < 240) labels.push(el.textContent.trim());
    return labels.some(v=>v && (product.test(v)||hiddenNames.has(v)));
  }
  function inspect(el) {
    const hide=excluded(el);
    if (hide!==el.hasAttribute('data-kw-mobile-excluded')) el.toggleAttribute('data-kw-mobile-excluded',hide);
  }
  function scan(node) {
    if (node.nodeType !== 1) return;
    if (node.matches(controls)) inspect(node);
    node.querySelectorAll(controls).forEach(inspect);
  }
  scan(document.documentElement);
  new MutationObserver(changes=>{
    if (indexManifests()) scan(document.documentElement);
    for (const change of changes) {
      const elem=change.target.nodeType===1?change.target:change.target.parentElement;
      const parent=elem?.closest(controls);
      if (parent) inspect(parent);
      change.addedNodes.forEach(scan);
    }
  }).observe(document.documentElement,{subtree:true,childList:true,characterData:true,attributes:true,
    attributeFilter:[...keys,'title','aria-label','href','src','data-i18n']});
  function stopEntry(e) {
    if (e.type==='keydown' && e.key!=='Enter' && e.key!==' ') return;
    const el=e.target.closest?.(controls);
    if (e.target.closest?.(direct+', [data-kw-mobile-excluded]') || (el && excluded(el))) {
      e.preventDefault(); e.stopImmediatePropagation();
    }
  }
  addEventListener('click',stopEntry,true);
  addEventListener('keydown',stopEntry,true);
})();
