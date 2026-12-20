package com.keepwork.mobile;

import android.app.KeyguardManager;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.util.Base64;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.IOException;
import java.util.LinkedHashMap;
import java.util.Map;

import static com.keepwork.mobile.CompanionPicker.*;
import static com.keepwork.mobile.RelayClient.MacApproval;
import static com.keepwork.mobile.RelayStore.HostProfile;

/** Mac approvals belong to the paired computer, independent of the active Agent thread.
 * Main-thread holder. Never retain a View, persist screen contents, or replay a decision. */
final class CompanionMac {
    private static final CompanionMac INSTANCE = new CompanionMac();
    private static final int RED = 0xffa04327;
    private static final int IMAGE_LIMIT = 2 * 1024 * 1024;
    private enum Op { STATUS, CAPTURE, REVOKE_SCREENSHOT, ALLOW, DENY, STOP, RESUME }
    static CompanionMac get() { return INSTANCE; }
    private CompanionMac() {}

    private CompanionSession owner;
    private RelayClient.Handshake peer;
    private String scope = "";
    private HostProfile host;
    private final Map<String, MacApproval> approvals = new LinkedHashMap<>();
    private boolean stopped;
    private Op busy;
    private volatile MacApproval submitting;
    private volatile long generation;
    private long revision;
    private volatile long preview;
    private String notice = "";
    private Bitmap image;
    private boolean hideApprovalImages;

    private static boolean same(HostProfile a, HostProfile b) {
        return a != null && b != null && a.id.equals(b.id) && a.deviceId.equals(b.deviceId)
                && a.token.equals(b.token) && a.certSha256.equals(b.certSha256);
    }

    private static boolean unlocked(Context context) {
        KeyguardManager manager = context.getSystemService(KeyguardManager.class);
        return manager != null && !manager.isDeviceLocked();
    }

    private boolean valid(CompanionSession s, HostProfile pin) {
        return s == owner && same(pin, host) && same(pin, s.target.host) && scope.equals(s.target.scope)
                && peer != null && peer == s.handshake && (pin.deviceId.isEmpty() || pin.deviceId.equals(peer.deviceId))
                && s.sameIdentity() && same(pin, s.store.activeHost());
    }

    private boolean bind(CompanionSession s) {
        // A reconnect to the same paired computer also replaces the handshake.
        if (s != owner || peer != s.handshake || !same(host, s.target.host) || !scope.equals(s.target.scope)) {
            generation++;
            preview++;
            approvals.clear();
            image = null;
            hideApprovalImages = false;
            stopped = false;
            busy = null;
            submitting = null;
            notice = "";
            owner = s;
            peer = s.handshake;
            scope = s.target.scope;
            host = s.target.host;
        }
        return valid(s, host);
    }

    int pending(String hostId) {
        return host != null && host.id.equals(hostId) && valid(owner, host)
                && peer.supportsMacControl ? approvals.size() : 0;
    }

    private boolean bindVoice(String hostId) {
        CompanionSession s = CompanionSession.current();
        return s != null && s.target.host != null && s.target.host.id.equals(hostId)
                && bind(s) && !stopped && busy != Op.STOP;
    }

    // Called on main. A transition invalidates even requests that have not left the worker queue.
    long beginVoice(HostProfile pin) {
        if (!bindVoice(pin.id) || !same(pin, host) || busy == Op.REVOKE_SCREENSHOT || busy == Op.RESUME)
            return -1;
        return preview;
    }

    static Bitmap decodeVoiceImage(String data) {
        return decode(bytes(data));
    }

    // Commit in the same main-thread turn as the voice receipt, with no second posted callback.
    void showVoiceImage(Bitmap decoded) {
        ++preview;
        image = decoded;
        notice = "已收到截图";
        owner.publish();
    }

    void add(String hostId, MacApproval approval) {
        if (approval == null || !bindVoice(hostId) || !peer.supportsMacControl) return;
        revision++;
        MacApproval previous = approvals.put(approval.id, visibleApproval(approval));
        if (previous != null && previous == submitting && previous != approval) submitting = null;
        owner.publish();
    }

    void screenshot(String hostId, byte[] bytes) {
        if (!bindVoice(hostId) || !peer.supportsScreenshots || !unlocked(owner.app)) return;
        final long request = ++preview;
        final HostProfile pin = host;
        final CompanionSession s = owner;
        s.net.execute(() -> {
            Bitmap decoded = decode(bytes);
            s.main.post(() -> {
                if (request != preview || !valid(s, pin) || stopped || !unlocked(s.app)) return;
                image = decoded;
                notice = image == null ? "截图无法显示" : "已收到截图";
                s.publish();
            });
        });
    }

    private static byte[] bytes(String data) {
        if (data == null || data.isEmpty() || data.length() > 3 * IMAGE_LIMIT / 2) return null;
        try { return Base64.decode(data, Base64.DEFAULT); }
        catch (IllegalArgumentException ignored) { return null; }
    }

    private static Bitmap decode(byte[] data) {
        if (data == null || data.length == 0 || data.length > IMAGE_LIMIT) return null;
        BitmapFactory.Options options = new BitmapFactory.Options();
        options.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(data, 0, data.length, options);
        if (options.outWidth <= 0 || options.outHeight <= 0 || options.outWidth > 8192 || options.outHeight > 8192)
            return null;
        options.inJustDecodeBounds = false;
        options.inSampleSize = 1;
        while (Math.max(options.outWidth, options.outHeight) / options.inSampleSize > 960) options.inSampleSize *= 2;
        return BitmapFactory.decodeByteArray(data, 0, data.length, options);
    }

    void refresh(CompanionSession s) {
        if (bind(s) && s.handshake.supportsMacControl) run(s, host, Op.STATUS, null);
    }

    void revokeScreenshotPermission(CompanionSession s) {
        final long epoch = s.selectionEpoch();
        final String key = s.target.key;
        if (!unlocked(s.app) || !bind(s) || !s.currentSelection(epoch, key)) {
            s.notice("请解锁手机并核对配对电脑");
            return;
        }
        final String unsupported = "电脑端不支持远程关闭截图免确认，请在电脑端设置";
        if (!s.handshake.supportsScreenshots) {
            notice = unsupported;
            s.notice(notice);
            return;
        }
        if (busy != null && busy != Op.STATUS) {
            s.notice("请等待当前电脑操作结束");
            return;
        }
        final HostProfile pin = host;
        final RelayClient.Handshake connection = peer;
        final long request = ++generation;
        // Do not roll back this boundary on an error or subsequent reauthorization.
        invalidateScreenshots();
        busy = Op.REVOKE_SCREENSHOT;
        notice = "正在关闭 Keepwork 截图免确认";
        s.publish();
        s.net.execute(() -> {
            String result;
            try {
                if (request != generation || connection != s.handshake || epoch != s.selectionEpoch() || !same(pin, s.store.activeHost())
                        || !s.sameIdentity() || !unlocked(s.app)) throw new IOException();
                RelayClient.revokeScreenshotPermission(pin);
                result = "已关闭 Keepwork 截图免确认，macOS 系统权限未变";
            } catch (IOException failure) {
                result = RelayClient.screenshotPermissionUnsupported(failure) ? unsupported
                        : "截图免确认设置未获确认，请在电脑端核对";
            }
            final String message = result;
            s.main.post(() -> {
                if (request != generation) return;
                busy = null;
                if (!valid(s, pin) || !s.currentSelection(epoch, key)) {
                    notice = "";
                    s.publish();
                    return;
                }
                notice = message;
                s.notice(notice);
            });
        });
    }

    private static boolean acknowledged(JSONObject reply, Op op, MacApproval approval) {
        if (reply == null || reply.has("error") || reply.has("supported") && !Boolean.TRUE.equals(reply.opt("supported"))
                || (reply.has("ok") || op != Op.CAPTURE) && !Boolean.TRUE.equals(reply.opt("ok"))) return false;
        JSONObject result = reply.optJSONObject("result");
        if (result != null && (result.has("error") || result.has("ok") && !Boolean.TRUE.equals(result.opt("ok"))))
            return false;
        boolean deny = op == Op.DENY;
        if (reply.has("status") && !(deny ? "declined" : "completed").equals(reply.opt("status"))) return false;
        if (approval != null) {
            // Rust confirms the decision and execution. Older relays return a status only.
            if (reply.has("approvalId") && !approval.id.equals(reply.opt("approvalId"))) return false;
            if (reply.has("decision") && !(deny ? "decline" : "accept").equals(reply.opt("decision"))) return false;
            if (reply.has("executed") && !Boolean.valueOf(!deny).equals(reply.opt("executed"))) return false;
            return reply.has("status") || (reply.has("decision") && reply.has("executed"));
        }
        if (op == Op.CAPTURE) return true;
        Object state = reply.has("stopped") ? reply.opt("stopped") : reply.opt("paused");
        if (!(state instanceof Boolean) || (reply.has("paused") && !state.equals(reply.opt("paused")))) return false;
        return op == Op.STATUS || Boolean.valueOf(op == Op.STOP).equals(state);
    }

    long previewVersion() { return preview; }

    private MacApproval visibleApproval(MacApproval a) {
        if (!hideApprovalImages || a.thumbnailBase64.isEmpty()) return a;
        return new MacApproval(a.id, a.tool, a.action, a.title, a.detail, "");
    }

    private void invalidateScreenshots() {
        clearPreview();
        hideApprovalImages = true;
        // Replace the card so an already rendered preview closure loses its identity check.
        approvals.replaceAll((id, a) -> visibleApproval(a));
    }

    private void clearPreview() {
        preview++;
        image = null;
    }

    private void run(CompanionSession s, HostProfile pin, Op op, MacApproval approval) {
        if (!valid(s, pin) || (op != Op.STATUS && !unlocked(s.app))) return;
        if (op == Op.CAPTURE ? !peer.supportsScreenshots : !peer.supportsMacControl) return;
        if (stopped && (op == Op.ALLOW || op == Op.CAPTURE || op == Op.STOP)) return;
        if (op == Op.RESUME && !stopped) return;
        if (approval != null && approvals.get(approval.id) != approval) return;
        if (busy != null && busy != Op.STATUS && (op != Op.STOP || busy == Op.STOP)) return;
        if (op == Op.STATUS && busy != null) return;
        if (op == Op.STOP || op == Op.RESUME) clearPreview();
        busy = op;
        submitting = approval;
        final RelayClient.Handshake connection = peer;
        final long previousPreview = op == Op.CAPTURE || op == Op.ALLOW ? ++preview : preview;
        long request = ++generation;
        long seen = revision;
        notice = op == Op.STATUS ? "正在同步 Mac 状态" : "等待 Mac 确认";
        s.publish();
        s.net.execute(() -> {
            try {
                if (!same(pin, s.store.activeHost()) || !s.sameIdentity() || (op != Op.STATUS && !unlocked(s.app))
                        || connection != s.handshake || request != generation
                        || (approval != null && approval != submitting)
                        || (op == Op.CAPTURE && previousPreview != preview)) throw new IOException();
                JSONObject reply;
                switch (op) {
                    case CAPTURE: reply = RelayClient.captureMacScreenshot(pin); break;
                    case STOP: reply = RelayClient.emergencyStopMac(pin, "android_emergency_stop"); break;
                    case RESUME: reply = RelayClient.resumeMacControl(pin); break;
                    case ALLOW:
                    case DENY:
                        reply = RelayClient.respondMacApproval(pin, approval.id, op == Op.ALLOW ? "accept" : "decline");
                        break;
                    default: reply = RelayClient.fetchMacStatus(pin);
                }
                if (!acknowledged(reply, op, approval)) throw new IOException();
                s.main.post(() -> {
                    if (request != generation) return;
                    busy = null;
                    submitting = null;
                    if (!valid(s, pin)) return;
                    if (approval != null && approvals.get(approval.id) != approval) {
                        notice = "审批已更新，请重新核对";
                    } else if (op == Op.STATUS) {
                        stopped = reply.optBoolean("stopped", reply.optBoolean("paused"));
                        if (Boolean.FALSE.equals(reply.opt("alwaysAllowScreenshots"))) invalidateScreenshots();
                        else if (Boolean.TRUE.equals(reply.opt("alwaysAllowScreenshots"))) hideApprovalImages = false;
                        JSONArray pending = reply.optJSONArray("pendingApprovals");
                        if (stopped) {
                            approvals.clear();
                            clearPreview();
                        } else if (seen == revision && pending != null) {
                            approvals.clear();
                            for (int i = 0; i < pending.length(); i++) {
                                MacApproval a = MacApproval.fromJson(pending.optJSONObject(i));
                                if (a != null) approvals.put(a.id, visibleApproval(a));
                            }
                        }
                        notice = stopped ? "Mac 控制已停止" : approvals.isEmpty() ? "暂无待审批操作" : "";
                    } else if (op == Op.STOP || op == Op.RESUME) {
                        stopped = reply.optBoolean("stopped", reply.optBoolean("paused", op == Op.STOP));
                        if (stopped) {
                            approvals.clear();
                            clearPreview();
                        }
                        notice = stopped ? "Mac 控制已停止" : "Mac 控制已恢复";
                    } else if (op == Op.CAPTURE) {
                        if (previousPreview == preview && unlocked(s.app)) {
                            screenshot(pin.id, bytes(reply.optString("imageBase64", reply.optString("dataBase64"))));
                            notice = "正在读取截图";
                        } else notice = "";
                    } else {
                        approvals.remove(approval.id);
                        notice = op == Op.ALLOW ? "Mac 操控已执行" : "已拒绝操作";
                        JSONObject result = reply.optJSONObject("result");
                        if (op == Op.ALLOW && !hideApprovalImages && connection.supportsScreenshots && previousPreview == preview
                                && result != null && result.has("afterScreenshotBase64"))
                            screenshot(pin.id, bytes(result.optString("afterScreenshotBase64")));
                    }
                    s.publish();
                });
            } catch (IOException failure) {
                s.main.post(() -> {
                    if (request != generation) return;
                    busy = null;
                    submitting = null;
                    if (!valid(s, pin)) return;
                    if (approval != null && approvals.get(approval.id) == approval) approvals.remove(approval.id);
                    if (op == Op.CAPTURE && previousPreview == preview && failure instanceof RelayClient.RelayException
                            && "SCREENSHOT_FORBIDDEN".equals(((RelayClient.RelayException) failure).code)) {
                        invalidateScreenshots();
                        notice = "截图未获许可，请在 Mac 上核对";
                    } else {
                        notice = op != Op.CAPTURE ? "结果未确认，请刷新 Mac 状态"
                                : previousPreview == preview ? "未能确认截图" : "";
                    }
                    s.publish();
                });
            }
        });
    }

    private void button(LinearLayout row, String title, int color, boolean enabled, Runnable action) {
        Context c = row.getContext();
        Button b = new Button(c);
        b.setText(title);
        b.setTextSize(14);
        b.setAllCaps(false);
        b.setTextColor(color);
        b.setBackground(shape(c, WHITE, 22, EDGE, 1));
        b.setPadding(dp(c, 4), dp(c, 6), dp(c, 4), dp(c, 6));
        b.setMinHeight(dp(c, 44));
        b.setEnabled(enabled);
        b.setAlpha(enabled ? 1f : .5f);
        final RelayClient.Handshake connection = peer;
        b.setOnClickListener(v -> {
            if (peer == connection && valid(owner, host) && unlocked(c)) action.run();
        });
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, -2, 1);
        lp.setMargins(dp(c, 2), dp(c, 3), dp(c, 2), dp(c, 3));
        row.addView(b, lp);
    }

    void render(CompanionSession s, LinearLayout parent) {
        Context c = parent.getContext();
        if (!unlocked(c) || !bind(s)) {
            parent.addView(text(c, "请解锁手机并确认配对电脑", 14, MUTED, false));
            return;
        }
        final HostProfile pin = host;
        final boolean ready = busy == null;
        parent.addView(text(c, "Mac · " + pin.label, 15, INK, true));
        if (!notice.isEmpty()) parent.addView(text(c, notice, 13, MUTED, false));
        LinearLayout tools = new LinearLayout(c);
        parent.addView(tools);
        if (peer.supportsMacControl)
            button(tools, "刷新", GREEN, ready, () -> run(s, pin, Op.STATUS, null));
        if (peer.supportsScreenshots)
            button(tools, "截图", GREEN, ready && !stopped, () -> run(s, pin, Op.CAPTURE, null));
        if (peer.supportsMacControl) {
            if (stopped) button(tools, "恢复", GREEN, ready, () -> run(s, pin, Op.RESUME, null));
            else button(tools, "紧急停止", RED, busy != Op.STOP, () -> run(s, pin, Op.STOP, null));
        }
        if (image != null) {
            ImageView view = new ImageView(c);
            view.setAdjustViewBounds(true);
            view.setMaxHeight(dp(c, 168));
            view.setScaleType(ImageView.ScaleType.FIT_CENTER);
            view.setContentDescription("来自 " + pin.label + " 的截图");
            view.setImageBitmap(image);
            parent.addView(view, new LinearLayout.LayoutParams(-1, -2));
            LinearLayout dismiss = new LinearLayout(c);
            parent.addView(dismiss);
            final Bitmap shown = image;
            button(dismiss, "清除截图", GREEN, true, () -> {
                if (image != shown) return;
                clearPreview();
                notice = "";
                s.publish();
            });
        }
        if (!peer.supportsMacControl) return;
        for (MacApproval a : approvals.values()) {
            LinearLayout card = new LinearLayout(c);
            card.setOrientation(LinearLayout.VERTICAL);
            card.setBackground(shape(c, 0xfffff4ed, 14, EDGE, 1));
            card.setPadding(dp(c, 8), dp(c, 8), dp(c, 8), dp(c, 8));
            parent.addView(card);
            card.addView(text(c, a.title, 14, RED, true));
            if (!a.detail.isEmpty()) card.addView(text(c, a.detail, 13, INK, false));
            LinearLayout actions = new LinearLayout(c);
            card.addView(actions);
            if (peer.supportsScreenshots && !a.thumbnailBase64.isEmpty())
                button(actions, "预览", GREEN, ready, () -> {
                    if (approvals.get(a.id) == a) screenshot(pin.id, bytes(a.thumbnailBase64));
                });
            button(actions, "拒绝", RED, ready, () -> run(s, pin, Op.DENY, a));
            button(actions, "允许执行", GREEN, ready && !stopped, () -> run(s, pin, Op.ALLOW, a));
        }
    }
}
