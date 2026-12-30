(() => {
    if (!['https://web.wechat.com','https://web2.wechat.com','https://wx.qq.com','https://wx2.qq.com'].includes(location.origin)) return '';
    const visible = (node, within) => {
        const rect = node.getBoundingClientRect();
        const style = getComputedStyle(node);
        return rect.width && rect.height && style.visibility === 'visible' && style.opacity !== '0' &&
            rect.bottom > Math.max(0, within.top) && rect.top < Math.min(innerHeight, within.bottom) &&
            rect.right > Math.max(0, within.left) && rect.left < Math.min(innerWidth, within.right);
    };
    const screen = {top:0, left:0, right:innerWidth, bottom:innerHeight};
    const one = selector => {
        const matches = [...document.querySelectorAll(selector)].filter(node => visible(node, screen));
        return matches.length === 1 ? matches[0] : null;
    };
    const title = one('.box_hd .title_name')?.innerText.trim();
    const chat = one('.chat_bd.scroll-content');
    if (!title || !chat) return '';
    const bounds = chat.getBoundingClientRect();
    const messages = [...chat.querySelectorAll('.bubble .plain')].filter(node => visible(node, bounds))
        .slice(-20).map(node => node.innerText.trim().slice(0, 1000)).filter(Boolean);
    return messages.length ? [title.slice(0, 200), ...messages].join('\n\n') : '';
})()
