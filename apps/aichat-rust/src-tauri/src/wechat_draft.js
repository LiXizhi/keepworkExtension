// Runs only in WebKit's isolated client world from the native draft sheet.
// The second call must still see the exact editor, title and chat from the first.
if (!['https://web.wechat.com','https://web2.wechat.com','https://wx.qq.com','https://wx2.qq.com'].includes(location.origin)) return '';
const one = selector => {
    const nodes = [...document.querySelectorAll(selector)].filter(node => {
        const rect = node.getBoundingClientRect(), style = getComputedStyle(node);
        return rect.width && rect.height && rect.bottom > 0 && rect.top < innerHeight &&
            rect.right > 0 && rect.left < innerWidth && style.visibility === 'visible' && style.opacity !== '0';
    });
    return nodes.length === 1 ? nodes[0] : null;
};
const title = one('.box_hd .title_name'), chat = one('.chat_bd.scroll-content');
const editor = one('#editArea[contenteditable=true], .box_ft [contenteditable=true]');
const name = title?.innerText.trim();
const previous = globalThis.kwDraftTarget;
delete globalThis.kwDraftTarget;
if (!name || !chat || !editor || !editor.isContentEditable || editor.textContent.length ||
    editor.querySelector('img,video,audio,[contenteditable=false]')) return '';
if (text === null) {
    globalThis.kwDraftTarget = {title, name, chat, editor};
    return name.slice(0,200);
}
if (!text.trim() || text.length > 2000 || previous?.title !== title || previous.name !== name ||
    previous.chat !== chat || previous.editor !== editor) return '';
editor.focus();
if (document.activeElement !== editor || !editor.isConnected || title.innerText.trim() !== name ||
    editor.textContent.length || editor.querySelector('img,video,audio,[contenteditable=false]')) return '';
const range = document.createRange();
range.selectNodeContents(editor);
range.collapse(true);
const selection = getSelection();
selection.removeAllRanges();
selection.addRange(range);
document.execCommand('insertText',false,text);
return editor.textContent === text ? 'filled' : '';
