package com.keepwork.mobile;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Bundle;
import android.provider.Settings;
import android.view.Gravity;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Toast;
import static com.keepwork.mobile.CompanionPicker.*;

/** Foreground microphone admission and full in-app fallback when overlays are unavailable. */
public final class CompanionActivity extends Activity implements CompanionSurface.Host, CompanionSession.Observer {
    private CompanionSurface surface;
    private V5Stage stage;
    private CompanionSession sessions;
    private OverlayPetView avatar;
    private String pendingTarget = "";
    private static final V5VoiceAdmission admission = new V5VoiceAdmission();
    private long pendingTapAt, admissionId;
    private boolean returnToOverlay, requested, permissionPending, startRequested;

    static void launch(Context context, boolean talk, String target) {
        launch(context, talk, target, android.os.SystemClock.elapsedRealtime());
    }

    static boolean launch(Context context, boolean talk, String target, long tapAt) {
        long id = talk ? admission.begin(tapAt, target, android.os.SystemClock.elapsedRealtime()) : 0;
        if (talk && id == 0) return true;
        Intent intent = new Intent(context, CompanionActivity.class)
                .putExtra("admission", id)
                .putExtra(VoiceSessionService.EXTRA_TAP_AT, tapAt)
                .putExtra("talk", talk).putExtra("target", target)
                .putExtra("fromOverlay", !(context instanceof Activity) && !target.isEmpty());
        // A short admission from another app must finish back into that app, even if
        // MainActivity already exists in its own background task.
        if (!(context instanceof Activity)) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK |
                Intent.FLAG_ACTIVITY_MULTIPLE_TASK | Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS |
                Intent.FLAG_ACTIVITY_NO_ANIMATION);
        try { context.startActivity(intent); return true; }
        catch (RuntimeException denied) {
            admission.cancel(id);
            Toast.makeText(context, "请从应用进入语音", Toast.LENGTH_LONG).show();
            return false;
        }
    }

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        pendingTarget = getIntent().getStringExtra("target");
        if (pendingTarget == null) pendingTarget = "";
        returnToOverlay = getIntent().getBooleanExtra("fromOverlay", false) && PetOverlayService.isRunning();
        admissionId = getIntent().getLongExtra("admission",0);
        requested = saved == null && getIntent().getBooleanExtra("talk", false);
        pendingTapAt = getIntent().getLongExtra(VoiceSessionService.EXTRA_TAP_AT, android.os.SystemClock.elapsedRealtime());
        sessions = CompanionSession.get(this);
        getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        if (V5Stage.enabled(this)) {
            stage = new V5Stage(this, this::finish, this::console);
            surface = stage.surface;
            if (!returnToOverlay || checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED)
                stage.setBackground(RiceUi.sky());
            stage.setFitsSystemWindows(true);
            setContentView(stage);
            if (saved == null && getIntent().getBooleanExtra("settings", false)) stage.showSettings();
            return;
        }
        surface = new CompanionSurface(this, sessions, this);
        ScrollView root = new ScrollView(this);
        root.setFillViewport(true);
        LinearLayout stack = new LinearLayout(this);
        stack.setGravity(Gravity.CENTER);
        stack.setOrientation(LinearLayout.VERTICAL);
        if (!returnToOverlay) stack.setBackgroundColor(PAPER);
        stack.setPadding(dp(this, 8), dp(this, 14), dp(this, 8), dp(this, 18));
        root.addView(stack);
        setContentView(root);
        stack.addView(surface.popup, new LinearLayout.LayoutParams(-2, -2));
        SceneCache cache = null;
        try { cache = SceneCache.shared(this); } catch (Exception ignored) {}
        avatar = new OverlayPetView(this, cache);
        avatar.setOnClickListener(v -> surface.show(CompanionSurface.Page.MORE));
        avatar.setContentDescription("角色与更多设置");
        stack.addView(avatar, new LinearLayout.LayoutParams(dp(this, 146), dp(this, 146)));
        stack.addView(surface.dock, new LinearLayout.LayoutParams(-2, -2));
        android.widget.Button back = PhoneUi.button(this, returnToOverlay ? "返回悬浮" : "返回应用", WHITE, GREEN, true);
        back.setOnClickListener(v -> finish());
        stack.addView(back);
        if (saved == null && getIntent().getBooleanExtra("settings", false))
            surface.show(CompanionSurface.Page.SETTINGS);
    }

    @Override protected void onStart() {
        super.onStart();
        if (stage != null) {
            stage.attach();
            sessions.observe(this);
            return;
        }
        PetOverlayService.setVoiceSheetOpen(true);
        avatar.setAnimVisible(true);
        surface.attach();
    }
    @Override protected void onPostResume() {
        super.onPostResume();
        continueVoiceRequest();
    }
    @Override public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) continueVoiceRequest();
    }
    static void cancelPendingVoice(String target) {
        admission.cancelTarget(target);
    }

    // The workspace may still be checking its WebView login before admission.begin().
    private static long workspaceVoiceEpoch;

    static Runnable guardWorkspaceTap(Runnable launch) {
        long epoch = workspaceVoiceEpoch;
        return () -> { if (epoch == workspaceVoiceEpoch) launch.run(); };
    }

    static void cancelPendingContextVoice(String target) {
        ++workspaceVoiceEpoch;
        admission.cancelContext(target);
    }

    private void continueVoiceRequest() {
        if (requested && !permissionPending && !isFinishing() && !isDestroyed()) {
            requested = false;
            if (admission.consume(admissionId, sessions.target.key, android.os.SystemClock.elapsedRealtime())) surface.askVoice(pendingTapAt);
            else sessions.notice("请核对目标后重新点语音气泡");
        }
    }
    @Override protected void onStop() {
        admission.cancel(admissionId);
        requested = false;
        startRequested = false;
        if (stage != null) {
            sessions.detach(this);
            stage.detach();
        } else {
            surface.detach();
            PetOverlayService.setVoiceSheetOpen(false);
            avatar.setAnimVisible(false);
        }
        super.onStop();
    }
    @Override protected void onDestroy() { if (stage != null) stage.destroy(); else avatar.destroy(); super.onDestroy(); }
    @Override public void onBackPressed() { surface.back(); }
    @Override public void changed() {
        if (stage == null) {
            avatar.setRole(sessions.target.role);
            if (!avatar.syncDragon(sessions)) avatar.setPetState(sessions.paused || sessions.muted ? PetState.IDLE :
                    ("listening".equals(sessions.state) || "buffering".equals(sessions.state)) ? PetState.LISTENING :
                    "speaking".equals(sessions.state) ? PetState.SPEAKING :
                    "thinking".equals(sessions.state) ? PetState.THINKING : PetState.IDLE);
        }
        if (returnToOverlay && startRequested && !requested && !permissionPending && !sessions.paused
                && sessions.calling() && pendingTarget.equals(sessions.target.key)
                && sessions.voiceKey.equals(VoiceSessionService.currentTarget())) finish();
    }
    @Override public void layout(boolean editor) {
        if (avatar != null) avatar.setDragonQuiet(!surface.chat());
    }
    @Override public void console() {
        if (PetOverlayService.isRunning()) {
            PetOverlayService.openConsole();
            finish();
        } else surface.show(CompanionSurface.Page.TASKS);
    }
    @Override public void close() { finish(); }
    @Override public void voice(CompanionSession.VoiceRequest request) {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            pendingTarget = sessions.target.key;
            if (permissionPending) return;
            permissionPending = true;
            new android.app.AlertDialog.Builder(this).setTitle("允许语音对话")
                    .setMessage("麦克风用于收音和语音问答。也可以只用键盘聊天。")
                    .setPositiveButton("下一步", (d,w) -> {
                        if (isFinishing() || isDestroyed() || !pendingTarget.equals(sessions.target.key) || !sessions.signedIn()) {
                            permissionPending = false;
                            sessions.notice("请重新核对登录和目标");
                            return;
                        }
                        requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, 112);
                    })
                    .setNegativeButton("使用键盘", (d,w) -> {
                        permissionPending = false;
                        surface.show(CompanionSurface.Page.CHAT_INPUT);
                    })
                    .setOnCancelListener(d -> permissionPending = false).show();
            return;
        }
        pendingTarget = sessions.target.key;
        startRequested = true;
        sessions.start(this, request);
    }
    @Override public void onRequestPermissionsResult(int request, String[] permissions, int[] result) {
        super.onRequestPermissionsResult(request, permissions, result);
        if (request != 112) return;
        permissionPending = false;
        requested = startRequested = false;
        if (isFinishing() || isDestroyed()) return;
        if (result.length > 0 && result[0] == PackageManager.PERMISSION_GRANTED) {
            sessions.notice("已授权，点语音气泡开始");
            if (returnToOverlay && PetOverlayService.isRunning()) finish();
        } else {
            returnToOverlay = false;
            new android.app.AlertDialog.Builder(this).setTitle("未获得麦克风权限")
                    .setMessage("可使用文字聊天，或在系统设置中允许录音。")
                    .setPositiveButton("使用键盘", (d,w) -> surface.show(CompanionSurface.Page.CHAT_INPUT))
                    .setNegativeButton("去设置", (d,w) -> startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                            Uri.parse("package:" + getPackageName())))).show();
        }
    }
}
