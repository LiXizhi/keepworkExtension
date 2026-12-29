// Reply pacing and listener recovery decisions; no transport or service state.
export const REPLY_HOUR = 3600000;
export const REPLY_MAX_WAIT = 600000;
// Count attempts conservatively (including unknown deliveries), shared by all
// senders in a conversation. Persisted timestamps also survive Stop/Start.
export function nextAutoReplyAt(times: number[], now: number): number {
    const recent = times.filter(time => time > now - REPLY_HOUR).sort((leftTimestamp,rightTimestamp) => leftTimestamp-rightTimestamp);
    if (!recent.length) return now;
    const last = recent[recent.length - 1];
    if (recent.length >= 20) return Math.max(now, recent[recent.length - 20] + REPLY_HOUR);
    let burst = 1;
    for (let i = recent.length - 1; i > 0 && recent[i] - recent[i-1] < REPLY_MAX_WAIT; i--) burst++;
    if (now - last >= REPLY_MAX_WAIT || burst < 6) return now;
    // Spread the remaining hourly budget rather than consuming it in a minute
    // and then leaving the conversation silent for most of an hour.
    const spacing = Math.max(60000, Math.ceil((recent[0] + REPLY_HOUR - last) / (21 - recent.length)));
    return Math.max(now, last + Math.min(REPLY_MAX_WAIT, spacing));
}
// Only failures requiring configuration/authorization repair leave automatic recovery.
const DINGTALK_IM_EVENT_KEYS = new Set([
    'user_im_message_receive_at',
    'user_im_message_receive_o2o_all',
    'user_im_message_receive_group_all',
    'user_im_message_receive_group',
]);
function dingtalkSubscriptionIdSafe(id: unknown): id is string {
    return typeof id === 'string' && id.length > 0 && id.length <= 256 && !id.startsWith('-') && /^[\x21-\x7e]+$/.test(id);
}
export function dingtalkHasLocalBusConflict(status: any): boolean {
    const consumers = status?.bus?.live?.consumers;
    if (Array.isArray(consumers)) return consumers.length > 0;
    const state = String(status?.bus?.entry?.state || '').trim();
    if (state.toLowerCase() === 'running') return true;
    if (state) return false;
    const holderPid = Number(status?.bus?.entry?.holder_pid || 0);
    return Number.isFinite(holderPid) && holderPid > 0;
}
function dingtalkSubscriptionIsBlocking(row: any): boolean {
    if (typeof row?.status === 'string' && row.status.toLowerCase() === 'deleted') return false;
    const key = typeof (row?.event_key ?? row?.eventKey) === 'string' ? String(row.event_key ?? row.eventKey).trim() : '';
    if (!key) return true;
    return DINGTALK_IM_EVENT_KEYS.has(key) || key.startsWith('user_im_message_receive_');
}
export function dingtalkHasBlockingSubscriptions(status: any): boolean {
    return Array.isArray(status?.subscriptions) && status.subscriptions.some(dingtalkSubscriptionIsBlocking);
}
export function dingtalkStaleImSubscriptionIds(status: any): string[] {
    if (!Array.isArray(status?.subscriptions)) return [];
    const seen = new Set<string>();
    const ids: string[] = [];
    for (const row of status.subscriptions) {
        if (typeof row?.status === 'string' && row.status.toLowerCase() === 'deleted') continue;
        const key = typeof (row?.event_key ?? row?.eventKey) === 'string' ? String(row.event_key ?? row.eventKey).trim() : '';
        if (!DINGTALK_IM_EVENT_KEYS.has(key)) continue;
        const subId = typeof (row?.subscribe_id ?? row?.subscribeId) === 'string' ? String(row.subscribe_id ?? row.subscribeId).trim() : '';
        if (!dingtalkSubscriptionIdSafe(subId) || seen.has(subId)) continue;
        seen.add(subId);
        ids.push(subId);
        if (ids.length >= 32) break;
    }
    return ids;
}
export function messagingNeedsRepair(error: any): boolean {
    const detail = typeof error?.detail === 'object' ? JSON.stringify(error.detail) : String(error?.detail || '');
    // Occupancy can outlive a daemon restart briefly. Keep checking read-only
    // status with backoff; never stop another listener or delete its subscriptions.
    return /identity does not match|DWS setup requires attention|DWS CLI unavailable|DWS CLI update required|Lark CLI unavailable|EACCES|EPERM|ENOENT|invalid.?grant|invalid.?token|refresh.?token.*expired|unauthenticated|unauthorized|login.required|permission.denied|forbidden|扫码|未登录/i.test(String(error?.message || error) + ' ' + detail);
}
export function messagingNeedsLogin(error: any): boolean {
    return /Select a current DingTalk CLI account|invalid.?grant|invalid.?token|token.*expired|unauthenticated|unauthorized|login.required|未登录/i.test(String(error?.message || error) + ' ' + JSON.stringify(error?.detail || ''));
}
