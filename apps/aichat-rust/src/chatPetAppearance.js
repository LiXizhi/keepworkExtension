// AIChat owns the pet's mood, visibility and user-selected scale.
let bumiStyle;
let buddy;
let originalTitle;

function installClientPetVisibility() {
  const mount = () => {
    if (document.getElementById("keepwork-client-pet-visibility")) return;
    const style = document.createElement("style");
    style.id = "keepwork-client-pet-visibility";
    style.textContent = "#petBuddy, #chatEmptyPet { display: none !important; }";
    (document.head || document.documentElement).appendChild(style);
  };
  if (document.documentElement) mount();
  else document.addEventListener("DOMContentLoaded", mount, { once: true });
}

const chatBumiActions = new Map([
  ["dance", "跳舞"], ["wave", "挥手"], ["handshake", "握手"], ["cheer", "欢呼"],
]);

function presentChatBumiActions(selection, source) {
  const id = "keepwork-chat-bumi-actions";
  let menu = document.getElementById(id);
  const actions = [...chatBumiActions];
  let selectedAction = selection;
  if (source === "robot" && Array.isArray(selection?.teachActions)) {
    for (const [index, label] of selection.teachActions.entries()) actions.push([`teach-${index}`, label]);
    selectedAction = actions[selection.selection]?.[0];
  }
  if (!bumiStyle || !actions.some(([action]) => action === selectedAction) || document.hidden) {
    if (!source || menu?.dataset.source === source) menu?.remove();
    return false;
  }
  const anchor = document.getElementById("petBuddy");
  const rect = anchor?.getBoundingClientRect();
  if (!rect?.width || !rect.height ||
      rect.right <= 0 || rect.bottom <= 0 || rect.left >= window.innerWidth || rect.top >= window.innerHeight ||
      getComputedStyle(anchor).visibility !== "visible") {
    menu?.remove();
    return false;
  }

  if (!menu) {
    menu = document.createElement("div");
    menu.id = id;
    menu.setAttribute("role", "listbox");
    menu.setAttribute("aria-label", "小布米动作");
    const style = document.createElement("style");
    style.textContent = `
      #${id} {
        position: fixed; z-index: 2147483646; display: grid; grid-template-columns: minmax(0, max-content);
        gap: 2px; padding: 4px; border-radius: 10px; pointer-events: none;
        box-sizing: border-box; max-width: calc(100vw - 16px); max-height: 50vh; overflow: auto;
        border: 1px solid var(--border-card, #ccc); box-shadow: 0 4px 16px rgba(0,0,0,.18);
        color: var(--text-primary, #222); background: var(--bg-card, #fff); font: 600 14px system-ui, sans-serif;
      }
      #${id} [role="option"] { padding: 5px 9px; border-radius: 6px; border: 2px solid transparent; overflow-wrap: anywhere; }
      #${id} [aria-selected="true"] { border-color: #bf622e; background: var(--bg-hover, rgba(128,128,128,.16)); }
    `;
    menu.append(style);
    document.body.append(menu);
  }
  const previous = [...menu.querySelectorAll("[data-action]")];
  if (previous.length !== actions.length || actions.some(([action, label], index) =>
    previous[index].dataset.action !== action || previous[index].textContent !== label)) {
    for (const item of previous) item.remove();
    for (const [action, label] of actions) {
      const item = document.createElement("span");
      item.dataset.action = action;
      item.setAttribute("role", "option");
      item.textContent = label;
      menu.append(item);
    }
  }
  menu.dataset.source = source;
  let selected;
  for (const item of menu.querySelectorAll("[data-action]")) {
    const active = item.dataset.action === selectedAction;
    item.setAttribute("aria-selected", String(active));
    if (active) selected = item;
  }
  const { width, height } = menu.getBoundingClientRect();
  const gap = 8;
  const left = rect.left + (rect.width - width) / 2;
  const above = rect.top - height - gap;
  const top = above >= gap ? above : rect.bottom + gap;
  menu.style.left = `${Math.max(gap, Math.min(left, window.innerWidth - width - gap))}px`;
  menu.style.top = `${Math.max(gap, Math.min(top, window.innerHeight - height - gap))}px`;
  if (selected.offsetTop < menu.scrollTop) menu.scrollTop = selected.offsetTop;
  const bottom = selected.offsetTop + selected.offsetHeight;
  if (bottom > menu.scrollTop + menu.clientHeight) menu.scrollTop = bottom - menu.clientHeight;
  return true;
}

function updateBumiTitle() {
  const current = document.getElementById("petBuddy");
  if (!current) return;
  if (current !== buddy || current.title !== "Bumi 机器人") originalTitle = current.title;
  buddy = current;
  buddy.title = "Bumi 机器人";
}

export function setChatPetAppearance(appearance, sheetUrl, stillUrl) {
  if (appearance !== "bumi") {
    presentChatBumiActions(null);
    if (!bumiStyle) return;
    bumiStyle.remove();
    bumiStyle = undefined;
    document.removeEventListener("aichat:pet-updated", updateBumiTitle);
    if (buddy?.title === "Bumi 机器人") buddy.title = originalTitle;
    buddy = undefined;
    return appearance === "follow";
  }
  if (bumiStyle || !document.documentElement) return;
  const sprites = "#petBuddy .pet-buddy-art, #chatEmptyPetSprite";
  bumiStyle = document.createElement("style");
  bumiStyle.textContent = `
    /* Resolve the page's multiplier before overriding it on the buddy. Both
       generations of composer layout then size and position their own hitbox. */
    :root { --bumi-pet-scale: calc(2 * var(--pet-size-scale, 1)); }
    #petBuddy, .pet-buddy-live-user-subtitle { --pet-size-scale: var(--bumi-pet-scale); }
    #chatEmptyPet {
      --bumi-hero-base: min(168px, 40vw);
      width: min(100%, calc(var(--bumi-hero-base) * var(--bumi-pet-scale)));
    }
    .chat-empty--classic #chatEmptyPet { --bumi-hero-base: 88px; }
    #chatEmptyPet .chat-empty-pet-stage { width: 100%; height: auto; aspect-ratio: 1; }
    ${sprites} {
      background-image: url("${sheetUrl}") !important;
      background-size: 400% 400% !important;
    }
    #chatEmptyPetName { font-size: 0; }
    #chatEmptyPetName::after { content: "Bumi 机器人"; font-size: 15px; }
    @media (prefers-reduced-motion: reduce) {
      ${sprites} { background-image: url("${stillUrl}") !important; animation: none !important; }
    }
  `;
  (document.head || document.documentElement).appendChild(bumiStyle);
  updateBumiTitle();
  document.addEventListener("aichat:pet-updated", updateBumiTitle);
}
