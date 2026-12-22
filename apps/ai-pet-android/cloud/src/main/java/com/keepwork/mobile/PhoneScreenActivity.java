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
    // Some devices silently refuse to open an Activity from an overlay.
    // Only the latest tap may open the explanation or show a failure hint.
    // All accesses, including the timeout, are on the main thread.
    static final class Launch {
        private long sequence;
        long begin() { return ++sequence; }
        boolean take(long id) {
            if (id == 0 || id != sequence) return false;
            ++sequence;
            return true;
        }
    }
    private static final Launch launch = new Launch();
    private Runnable restoreOverlay;
    private boolean choosing;

    static void launch(Context context, CompanionSession session) {
        long id = launch.begin();
        Intent intent = new Intent(context, PhoneScreenActivity.class)
                .putExtra("launchId", id)
                .putExtra("owner", session.target.key).putExtra("epoch", session.selectionEpoch())
                .putExtra("voice", session.voiceKey);
        boolean floating = !(context instanceof Activity);
        if (floating) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                | Intent.FLAG_ACTIVITY_MULTIPLE_TASK | Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS);
        try { context.startActivity(intent); }
        catch (RuntimeException denied) {
            if (launch.take(id)) unavailable(context, floating);
            return;
        }
        if (floating) session.main.postDelayed(() -> {
            if (launch.take(id) && session == CompanionSession.current()
                    && PhoneScreenService.active() == null
                    && session.acceptsScreenRequest(intent.getLongExtra("epoch", -1),
                            intent.getStringExtra("owner"), intent.getStringExtra("voice")))
                unavailable(context, true);
        }, 2500L);
    }

    private static void unavailable(Context context, boolean floating) {
        Toast.makeText(context, floating
                ? "未打开授权页，请点「返回应用」再选「更多 → 看手机屏幕」"
                : "未打开授权页，请从「更多 → 看手机屏幕」重试", Toast.LENGTH_LONG).show();
    }

    private CompanionSession owner() {
        CompanionSession session = CompanionSession.current();
        Intent launch = getIntent();
        return session != null && PhoneScreenService.active() == null
                && session.acceptsScreenRequest(launch.getLongExtra("epoch", -1), launch.getStringExtra("owner"),
                        launch.getStringExtra("voice")) ? session : null;
    }

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        if (!launch.take(getIntent().getLongExtra("launchId", 0))) { finish(); return; }
        CompanionSession session = owner();
        if (saved != null || session == null) { refused(); return; }
        new AlertDialog.Builder(this).setTitle("让伙伴看手机屏幕？")
                .setMessage((session.calling() ? "通话会继续。授权后，请回到共享的应用重新提问。\n\n" : "")
                        + "请只共享需要看的应用，避开密码、验证码和私人通知。\n\n"
                        + "语音收听时约每秒截屏一次。内存只留最新一张，替换、满 2.5 秒或停止时删除，不存入相册。\n\n"
                        + "看屏提问或发送陪伴文字时，Keepwork 会收到一张图和问题。语音看视频按提问取单帧。手机最多保留上次的简短画面特征 90 秒，供对比和趣味配音。停止共享时清除。"
                        + (BuildConfig.PERSONAL_VOICE ? "使用个人声线时，伙伴听到明确看屏指令后，可能在你说完前用已识别的问题提前读图。确认问题和画面后，简短的外观、位置、数字和视频描述可提前用个人声线合成。结果以文字经配对的 Mac 发给个人豆包项目，可能额外计费并进入对话记录。" : "") + "\n\n"
                        + "共享时悬浮角色会缩小，轻点角色可展开控制。也可在通知或「更多」里停止共享。锁屏、挂断或满 10 分钟时自动停止。")
                .setNegativeButton("取消", (d, w) -> finish())
                .setOnCancelListener(d -> finish())
                .setPositiveButton("选择共享范围", (d, w) -> {
                    if (owner() == null) { refused(); return; }
                    try {
                        startActivityForResult(getSystemService(MediaProjectionManager.class)
                                .createScreenCaptureIntent(), REQUEST);
                        choosing = true;
                    } catch (RuntimeException denied) { refused(); }
                }).show();
    }

    @Override protected void onStart() {
        super.onStart();
        if (!isFinishing() && restoreOverlay == null)
            restoreOverlay = PetOverlayService.holdScreenPrompt(owner());
    }

    private void releaseOverlay() {
        Runnable restore = restoreOverlay;
        restoreOverlay = null;
        if (restore != null) restore.run();
    }

    @Override protected void onStop() {
        // Opening the system picker also stops this translucent activity.
        if (!choosing || isFinishing()) releaseOverlay();
        super.onStop();
    }

    @Override protected void onDestroy() {
        releaseOverlay();
        super.onDestroy();
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        choosing = false;
        if (request != REQUEST || result != RESULT_OK || data == null) { finish(); return; }
        CompanionSession session = owner();
        if (session == null) { refused(); return; }
        try {
            startForegroundService(new Intent(this, PhoneScreenService.class)
                    .putExtra("owner", session.target.key).putExtra("epoch", session.selectionEpoch())
                    .putExtra("voice", session.voiceKey)
                    .putExtra("grant", data));
        } catch (RuntimeException denied) { refused(); return; }
        finish();
    }

    private void refused() {
        Toast.makeText(this, "未开启共享，请核对登录和当前会话后重试", Toast.LENGTH_LONG).show();
        finish();
    }
}
