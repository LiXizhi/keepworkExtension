package com.keepwork.mobile;

import org.json.JSONArray;
import org.json.JSONObject;

/** Standalone synthetic checks. Requires a runnable org.json implementation, not the Android stub jar. */
public final class VoiceMacReceiptTest {
    private static int checks;
    private static JSONObject json(Object... entries) throws Exception {
        JSONObject o = new JSONObject();
        for (int i = 0; i < entries.length; i += 2) o.put((String)entries[i], entries[i + 1]);
        return o;
    }

    private static void expect(String expected, JSONObject reply, boolean capture, boolean listing) {
        VoiceMacReceipt.Outcome result = VoiceMacReceipt.classify(reply, listing ? "mac_apps" : "computer_use",
                capture ? "screenshot" : listing ? "list_windows" : "click", "S_IMAGE"::equals);
        JSONObject out = result.forVoice();
        if (!expected.equals(out.opt("status")) || !Boolean.valueOf(!expected.equals("failed")).equals(out.opt("ok"))
                || out.length() != 3 || out.optString("summary").isEmpty() || out.toString().contains("S_"))
            throw new AssertionError("receipt " + checks + " expected " + expected + ", got " + result);
        checks++;
    }

    public static void main(String[] args) throws Exception {
        for (String pending : new String[]{"pending_approval", "approval_required"}) {
            for (String key : new String[]{"id", "approvalId"}) {
                JSONObject card = json(key, "S_ID", "title", "示例操作", "detail", "S_DETAIL",
                        "thumbnailJpegBase64", "S_THUMB", "params", json("text", "S_PROMPT"));
                JSONObject reply = json("approval", card, "status", pending);
                expect("pending_approval", reply, false, false);
                card.put("title", "S_失败审批");
                expect("pending_approval", reply.put("approvalId", "S_ID"), false, false);
                expect("failed", reply.put("approvalId", "S_OTHER"), false, false);
            }
            expect("pending_approval", json("status",pending,"approvalId","S_ID","executed",false),false,false);
            for (Object id : new Object[]{"", " ", 42, true})
                expect("failed",json("status",pending,"approvalId",id),false,false);
            expect("failed",json("status",pending,"approval",json("id","x","approvalId","y")),false,false);
            expect("failed",json("status",pending,"approvalId","S_ID","executed",true),false,false);
            expect("failed",json("status",pending,"approvalId","S_ID","result",json("executed",true)),false,false);
            expect("failed",json("status",pending),false,false);
        }
        for (JSONObject invalid : new JSONObject[]{json("ok",false),json("error","审批 S_ERROR"),
                json("supported",false),json("executed",false),json("stopped",true),json("paused",true),
                json("status","declined"),json("status","queued"),json("ok","true"),json("decision","accept"),
                json("approvalId","S_ID")}) {
            expect("failed", invalid,false,false);
            expect("failed", json("ok",true,"result",invalid),false,false);
            expect("failed", invalid.put("imageBase64","S_IMAGE"),true,false);
        }
        for (String field : new String[]{"tool", "action"}) {
            String match = field.equals("tool") ? "computer_use" : "click";
            JSONObject approval = json("id","S_ID",field,match);
            JSONObject pending = json("status","pending_approval","approval",approval);
            expect("pending_approval",pending,false,false);
            expect("completed",json("ok",true,field,match),false,false);
            for (Object bad : new Object[]{"",match+" ",42,"S_MISMATCH"}) {
                expect("failed",json("ok",true,field,bad),false,false);
                expect("failed",json("ok",true,"result",json(field,bad)),false,false);
                expect("failed",pending.put("approval",approval.put(field,bad)),false,false);
            }
        }
        expect("failed",json("status","pending_approval","approval",json("id","S_ID"),
                "apps",new JSONArray()),false,false);
        expect("failed",json("status","approval_required","approvalId","S_ID","apps",new JSONArray()),false,true);
        expect("failed",json("imageBase64","S_IMAGE","action","click"),true,false);
        expect("completed",json("imageBase64","S_IMAGE","action","screenshot"),true,false);
        expect("failed", null,false,false);
        expect("failed", json(),false,false);
        expect("failed", json("status","completed","approvalId","S_ID"),false,false);
        expect("failed", json("ok",true,"result","S_RAW"),false,false);
        for (JSONObject success : new JSONObject[]{json("ok",true),json("status","completed"),json("executed",true),
                json("ok",true,"result",json("afterScreenshotBase64","S_AFTER"))})
            expect("completed",success,false,false);
        JSONObject apps = json("apps", new JSONArray().put(json("name","S_审批失败")));
        expect("completed",apps,false,true);
        expect("failed",apps,false,false);
        expect("failed",json("apps",new JSONArray().put("S_RAW")),false,true);
        for (String key : new String[]{"imageBase64","dataBase64"}) {
            expect("completed",json(key,"S_IMAGE"),true,false);
            expect("failed",json(key,"S_INVALID"),true,false);
            expect("failed",json(key,""),true,false);
        }
        expect("failed",json("ok",true),true,false);
        expect("failed",json("imageBase64","S_IMAGE","dataBase64","S_OTHER"),true,false);
        System.out.println("VoiceMacReceiptTest passed " + checks + " checks");
    }
}
