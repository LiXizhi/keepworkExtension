package com.keepwork.mobile;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.Intent;
import android.media.projection.MediaProjectionManager;
import android.os.Bundle;
import android.view.WindowManager;
import android.widget.Toast;

/** Only a visible, explicit user gesture can request a projection. A restored activity has no grant. */
public final class PhoneScreenActivity extends Activity {
    private static final int REQUEST = 403;

    static void launch(Context context, CompanionSession session) {
        Intent intent = new Intent(context, PhoneScreenActivity.class)
                .putExtra("owner", session.target.key).putExtra("epoch", session.selectionEpoch())
                .putExtra("voice", session.voiceKey);
        if (!(context instanceof Activity)) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                | Intent.FLAG_ACTIVITY_MULTIPLE_TASK | Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS);
        try { context.startActivity(intent); }
        catch (RuntimeException denied) {
            Toast.makeText(context, "请从「更多 → 偏好与授权」开启屏幕共享", Toast.LENGTH_LONG).show();
        }
    }

    private CompanionSession owner() {
        CompanionSession session = CompanionSession.current();
        Intent launch = getIntent();
        return session != null && PhoneScreenService.active() == null
                && session.voiceKey.equals(launch.getStringExtra("voice")) && !session.waitingForReply()
                && session.currentSelection(launch.getLongExtra("epoch", -1), launch.getStringExtra("owner"))
                && session.signedIn() && CompanionTextClient.supported() ? session : null;
    }

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        CompanionSession session = owner();
        if (saved != null || session == null) { refused(); return; }
        if (session.calling() || session.connecting) {
            new AlertDialog.Builder(this).setTitle("通话仍在进行")
                    .setMessage("如需看手机屏幕，请先手动挂断，选择共享范围后再开麦。")
                    .setPositiveButton("返回通话", (d, w) -> finish())
                    .setOnCancelListener(d -> finish()).show();
            return;
        }
        new AlertDialog.Builder(this).setTitle("让伙伴看手机屏幕？")
                .setMessage("请只共享需要看的应用，避开密码、验证码和私人通知。\n\n"
                        + "语音收听时约每秒截屏一次。内存只留最新一张，替换、满 2.5 秒或停止时删除，不存入相册。\n\n"
                        + "看屏提问或发送陪伴文字时，Keepwork 会收到一张图和问题。"
                        + (BuildConfig.PERSONAL_VOICE ? "元气小龙女听到明确看屏指令后，可能在你说完前用已识别的问题提前读图。看屏结果以文字经配对的 Mac 发给个人豆包项目，可能进入对话记录。" : "") + "\n\n"
                        + "在通知或「更多」可随时停止。锁屏、挂断或满 10 分钟时自动停止。")
                .setNegativeButton("取消", (d, w) -> finish())
                .setOnCancelListener(d -> finish())
                .setPositiveButton("选择共享范围", (d, w) -> {
                    if (owner() == null) { refused(); return; }
                    try {
                        startActivityForResult(getSystemService(MediaProjectionManager.class)
                                .createScreenCaptureIntent(), REQUEST);
                    } catch (RuntimeException denied) { refused(); }
                }).show();
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != REQUEST || result != RESULT_OK || data == null) { finish(); return; }
        CompanionSession session = owner();
        if (session == null || session.calling() || session.connecting) { refused(); return; }
        try {
            startForegroundService(new Intent(this, PhoneScreenService.class)
                    .putExtra("owner", session.target.key).putExtra("epoch", session.selectionEpoch())
                    .putExtra("grant", data));
        } catch (RuntimeException denied) { refused(); return; }
        finish();
    }

    private void refused() {
        Toast.makeText(this, "未开启共享，请核对登录和当前会话后重试", Toast.LENGTH_LONG).show();
        finish();
    }
}
