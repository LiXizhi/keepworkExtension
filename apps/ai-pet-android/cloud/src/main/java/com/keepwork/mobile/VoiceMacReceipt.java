package com.keepwork.mobile;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.util.function.Predicate;

/** Only these fixed fields may enter the voice conversation. Relay payloads stay local. */
final class VoiceMacReceipt {
    enum Outcome {
        FAILED("failed", "未确认 Mac 操作结果，请在原电脑核对，勿自动重试。"),
        EXPIRED("failed", "Mac 请求已失效，请在原电脑核对，勿自动重试。"),
        UNAVAILABLE("failed", "请先解锁手机并核对电脑连接和授权。"),
        CARD("pending_approval", "已提交，等待你在手机确认，尚未执行。"),
        PENDING("pending_approval", "等待审批，尚未执行，请在手机控制台刷新核对。"),
        CAPTURED("completed", "已收到 Mac 截图。"),
        COMPLETED("completed", "电脑已确认完成该操作。");

        final String status, summary;
        Outcome(String status, String summary) { this.status = status; this.summary = summary; }

        JSONObject forVoice() {
            try {
                return new JSONObject().put("ok", !"failed".equals(status))
                        .put("status", status).put("summary", summary);
            } catch (JSONException impossible) { throw new IllegalStateException(impossible); }
        }
    }

    private VoiceMacReceipt() {}

    private static boolean valid(JSONObject r) {
        return r != null && !r.has("error") && !r.has("decision")
                && (!r.has("ok") || Boolean.TRUE.equals(r.opt("ok")))
                && (!r.has("supported") || Boolean.TRUE.equals(r.opt("supported")))
                && (!r.has("stopped") || Boolean.FALSE.equals(r.opt("stopped")))
                && (!r.has("paused") || Boolean.FALSE.equals(r.opt("paused")));
    }

    private static boolean cleanId(Object id) {
        return id instanceof String && !((String) id).trim().isEmpty() && id.equals(((String) id).trim());
    }

    private static boolean validApproval(JSONObject r) {
        Object id = r.opt("approvalId");
        if (r.has("approvalId") && !cleanId(id)) return false;
        if (!r.has("approval")) return id != null;
        JSONObject a = r.optJSONObject("approval");
        if (a == null) return false;
        Object nested = a.has("id") ? a.opt("id") : a.opt("approvalId");
        return cleanId(nested) && (!a.has("approvalId") || nested.equals(a.opt("approvalId")))
                && (id == null || id.equals(nested));
    }

    static String image(JSONObject r) {
        Object primary = r.opt("imageBase64"), legacy = r.opt("dataBase64");
        Object value = r.has("imageBase64") ? primary : legacy;
        if (!(value instanceof String) || (r.has("dataBase64") && !value.equals(legacy))) return "";
        return (String) value;
    }

    // Compare only fields sent by the relay, before MacApproval supplies legacy defaults.
    private static boolean matchesEcho(JSONObject r, String tool, String action) {
        return (!r.has("tool") || tool.equals(r.opt("tool")))
                && (!r.has("action") || action.equals(r.opt("action")));
    }

    static Outcome classify(JSONObject r, String tool, String action, Predicate<String> validImage) {
        if (!valid(r) || !matchesEcho(r, tool, action)) return Outcome.FAILED;
        boolean capture = "computer_use".equals(tool) && "screenshot".equals(action);
        boolean listing = "mac_apps".equals(tool)
                && ("list_running_apps".equals(action) || "list_windows".equals(action));
        Object status = r.opt("status");
        boolean pending = "pending_approval".equals(status) || "approval_required".equals(status);
        if (r.has("result")) {
            JSONObject nested = r.optJSONObject("result");
            if (!valid(nested) || !matchesEcho(nested, tool, action)
                    || nested.has("approval") || nested.has("approvalId")
                    || (nested.has("executed") && !Boolean.valueOf(!pending).equals(nested.opt("executed")))
                    || (nested.has("status") && (pending || !"completed".equals(nested.opt("status")))))
                return Outcome.FAILED;
        }
        if (r.has("executed") && !Boolean.valueOf(!pending).equals(r.opt("executed"))) return Outcome.FAILED;
        if (pending) {
            if (capture || r.has("apps") || !validApproval(r)) return Outcome.FAILED;
            if (!r.has("approval")) return Outcome.PENDING;
            return matchesEcho(r.optJSONObject("approval"), tool, action) ? Outcome.CARD : Outcome.FAILED;
        }
        if (r.has("approval") || r.has("approvalId") || (r.has("status") && !"completed".equals(status)))
            return Outcome.FAILED;
        if (capture) {
            String data = image(r);
            return !data.isEmpty() && validImage.test(data) ? Outcome.CAPTURED : Outcome.FAILED;
        }
        if (r.has("apps")) {
            JSONArray apps = r.optJSONArray("apps");
            if (!listing || apps == null) return Outcome.FAILED;
            for (int i = 0; i < apps.length(); i++) {
                JSONObject app = apps.optJSONObject(i);
                if (app == null || (app.has("name") && !(app.opt("name") instanceof String))) return Outcome.FAILED;
            }
            return Outcome.COMPLETED;
        }
        return r.has("ok") || r.has("status") || r.has("executed") ? Outcome.COMPLETED : Outcome.FAILED;
    }
}
