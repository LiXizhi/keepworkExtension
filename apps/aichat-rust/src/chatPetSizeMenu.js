// Embedded in the desktop chat page. AIChat renders the pet from its root
// scale and restores that preference the next time it opens.
const chatPetSizePreference = "aichat_pet_buddy_size";
const chatPetSizeProperty = "--pet-size-scale";

function hasFixedChatPetSize() {
  const url = new URL(window.location.href);
  const fixedScale = url.searchParams.get("petSize") ?? new URLSearchParams(url.hash.slice(1)).get("petSize");
  return Boolean(fixedScale?.trim());
}

function setChatPetSize(scale) {
  if (hasFixedChatPetSize()) return;
  try {
    if (scale === 1) localStorage.removeItem(chatPetSizePreference);
    else localStorage.setItem(chatPetSizePreference, String(scale));
  } catch { /* The size can still change for this page. */ }
  document.documentElement.style.setProperty(chatPetSizeProperty, String(scale));
  const sizeSelect = document.getElementById("gsPetBuddySize");
  if (sizeSelect) sizeSelect.value = String(scale);
}

export function installChatPetSizeMenu(scales) {
  let closeMenu;

  document.addEventListener("contextmenu", event => {
    closeMenu?.();
    const target = event.target;
    if (target?.id !== "petBuddy" && !target?.closest?.("#petBuddy .pet-buddy-art")) return;
    const root = document.documentElement;
    const scale = Number(root.style.getPropertyValue(chatPetSizeProperty));
    const index = scales.indexOf(scale);
    // Pages without adjustable pet sizing and explicitly sized embeds keep
    // their own presentation.
    if (index < 0 || hasFixedChatPetSize()) return;
    event.preventDefault();
    event.stopPropagation();

    const english = /^en\b/i.test(root.lang);
    const previousFocus = document.activeElement;
    const menu = document.createElement("div");
    menu.setAttribute("role", "menu");
    menu.setAttribute("aria-label", english ? "Pet size" : "宠物大小");
    menu.id = "keepwork-chat-pet-size-menu";
    const style = document.createElement("style");
    style.textContent = `
      #keepwork-chat-pet-size-menu {
        position: fixed; z-index: 2147483646; width: max-content; padding: 4px;
        border: 1px solid var(--border-card, #ccc); border-radius: 8px;
        color: var(--text-primary, #222); background: var(--bg-card, #fff);
        box-shadow: 0 4px 16px rgba(0,0,0,.18); font: 13px system-ui, sans-serif;
      }
      #keepwork-chat-pet-size-menu button {
        display: flex; align-items: center; justify-content: space-between; gap: 20px;
        width: 100%; min-width: 108px; padding: 6px 10px; border: 0; border-radius: 4px;
        color: inherit; background: transparent; font: inherit; cursor: pointer;
      }
      #keepwork-chat-pet-size-menu button:enabled:is(:hover, :focus-visible) { background: var(--bg-hover, rgba(128,128,128,.16)); }
      #keepwork-chat-pet-size-menu button:disabled { opacity: .42; cursor: default; }
    `;
    menu.append(style);
    function close(restoreFocus = false) {
      menu.remove();
      closeMenu = undefined;
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("blur", dismiss);
      window.removeEventListener("resize", dismiss);
      if (restoreFocus && previousFocus?.isConnected) previousFocus.focus({ preventScroll: true });
    }
    function dismiss() { close(); }
    function outside(e) { if (!menu.contains(e.target)) close(); }
    function addItem(label, next) {
      const button = document.createElement("button");
      button.type = "button";
      button.setAttribute("role", "menuitem");
      button.textContent = label;
      button.disabled = next === undefined;
      if (!button.disabled) {
        const multiplier = document.createElement("span");
        multiplier.textContent = next + "×";
        button.append(multiplier);
        button.addEventListener("click", () => {
          setChatPetSize(next);
          close(true);
        });
      }
      menu.append(button);
    }
    addItem(english ? "Enlarge" : "放大", scales[index + 1]);
    addItem(english ? "Shrink" : "缩小", scales[index - 1]);
    document.body.append(menu);
    const bounds = menu.getBoundingClientRect();
    menu.style.left = Math.max(0, Math.min(event.clientX, window.innerWidth - bounds.width)) + "px";
    menu.style.top = Math.max(0, Math.min(event.clientY, window.innerHeight - bounds.height)) + "px";
    const items = Array.from(menu.querySelectorAll("button:enabled"));
    items[0].focus({ preventScroll: true });
    menu.addEventListener("keydown", e => {
      if (e.key === "Escape" || e.key === "Tab") close(true);
      else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const step = e.key === "ArrowDown" ? 1 : -1;
        items[(items.indexOf(document.activeElement) + step + items.length) % items.length].focus();
      } else return;
      if (e.key !== "Tab") e.preventDefault();
      e.stopPropagation();
    });
    closeMenu = close;
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("resize", dismiss);
    window.addEventListener("blur", dismiss);
  }, true);
}
