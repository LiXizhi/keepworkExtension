package com.keepwork.mobile;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Context;
import android.graphics.Rect;
import android.graphics.drawable.Drawable;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.Gravity;
import android.view.View;
import android.view.WindowInsets;
import android.view.inputmethod.InputMethodManager;
import android.webkit.*;
import android.widget.*;
import org.json.JSONObject;
import java.io.*;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import static com.keepwork.mobile.PhoneUi.*;

public final class MainActivity extends Activity {
    private static final String LOCAL = "https://pet-cache.baifan.invalid";
    private static final String CHAT = BuildConfig.CHAT_URL;
    private static final int WORK = 0, CHAT_TAB = 1, GALLERY = 2;
    private final Button[] tabs = new Button[3];
    private final int[] icons = {R.drawable.nav_work, R.drawable.nav_chat, R.drawable.nav_gallery};
    private FrameLayout root, pages, chatPage;
    private LinearLayout shell, navigation, chatError;
    private View picker;
    private WebView chat, gallery;
    private ProgressBar chatLoading;
    private SceneCache cache;
    private WorkingPet pet;
    private WorkspacePane workspace;
    private ChatWorkspaceBridge bridge;
    private int active;
    private boolean keyboard, chatFailed, resumed, touching;
    private PetStandby standby;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        root = new FrameLayout(this);
        root.setBackgroundColor(PAPER);
        setContentView(root);
        applyInsets();
        try {
            cache = SceneCache.shared(this);
        } catch (Exception e) {
            TextView error = text(this, "无法读取随包安装的动作目录，请重新安装应用。", 16, INK, false);
            pad(error, 24, 24);
            root.addView(error);
            return;
        }
        pet = new WorkingPet(this, cache, this::openPicker);
        standby = new PetStandby(this, root, pet, () -> selectPage(CHAT_TAB));
        if (hasConfirmedRole()) {
            buildShell();
            selectPage(state == null ? WORK : state.getInt("tab", WORK));
            if (state != null && state.getBoolean("changingRole")) openPicker();
            if (getIntent() != null && getIntent().getBooleanExtra("openRemoteSettings", false)) {
                root.post(standby::remoteSettings);
            } else if (state == null && !standby.hasPairedHost()) {
                root.post(standby::remoteSettings);
            }
        } else openPicker();
    }
    private boolean hasConfirmedRole() {
        return !pet.role().isEmpty() && getSharedPreferences("working-pet", MODE_PRIVATE)
                .getBoolean("confirmed-on-phone", false);
    }
    private void applyInsets() {
        getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR);
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
            root.setOnApplyWindowInsetsListener((v, insets) -> {
                android.graphics.Insets safe = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                v.setPadding(safe.left, safe.top, safe.right, safe.bottom);
                setKeyboard(insets.isVisible(WindowInsets.Type.ime()));
                return WindowInsets.CONSUMED;
            });
            root.requestApplyInsets();
        } else {
            root.getViewTreeObserver().addOnGlobalLayoutListener(() -> {
                Rect area = new Rect();
                root.getWindowVisibleDisplayFrame(area);
                setKeyboard(root.getRootView().getHeight() - area.bottom > dp(this, 120));
            });
        }
    }
    private void setKeyboard(boolean visible) {
        if (visible != keyboard) {
            keyboard = visible;
            syncChrome();
        }
    }
    private void hideKeyboard() {
        ((InputMethodManager)getSystemService(Context.INPUT_METHOD_SERVICE)).hideSoftInputFromWindow(root.getWindowToken(), 0);
    }
    private void openPicker() {
        if (picker != null) return;
        hideKeyboard();
        if (shell != null) shell.setVisibility(View.GONE);
        picker = new CompanionPicker(this, pet.role(), id -> {
            boolean changed = !id.equals(pet.role());
            pet.setRole(id);
            PetOverlayService.syncRole(this, id);
            getSharedPreferences("working-pet", MODE_PRIVATE).edit().putBoolean("confirmed-on-phone", true).apply();
            dismissPicker();
            if (shell == null) {
                buildShell();
                selectPage(WORK);
                rearmStandby();
                if (!standby.hasPairedHost()) {
                    root.post(standby::remoteSettings);
                }
            } else if (changed && gallery != null) {
                gallery.evaluateJavascript("window.selectCompanion && window.selectCompanion(" + JSONObject.quote(id) + ")", null);
            }
        });
        root.addView(picker);
        rearmStandby();
    }
    private void dismissPicker() {
        root.removeView(picker);
        picker = null;
        if (shell != null) shell.setVisibility(View.VISIBLE);
        rearmStandby();
    }
    private void buildShell() {
        shell = new LinearLayout(this);
        shell.setOrientation(LinearLayout.VERTICAL);
        shell.setBackgroundColor(PAPER);
        root.addView(shell);
        shell.addView(pet, new LinearLayout.LayoutParams(-1, -2));
        pages = new FrameLayout(this);
        shell.addView(pages, new LinearLayout.LayoutParams(-1, 0, 1));
        workspace = new WorkspacePane(this, () -> selectPage(CHAT_TAB), pet,
                standby::toggleOverlay, standby::remoteSettings, standby::settings,
                this::openRealtimeVoice, this::rearmStandby);
        pages.addView(workspace);
        navigation = new LinearLayout(this);
        navigation.setBackgroundColor(WHITE);
        pad(navigation, 8, 4);
        shell.addView(navigation);
        String[] labels = {"工作区", "聊天", "动作图册"};
        for (int n = 0; n < tabs.length; n++) {
            final int index = n;
            Button b = button(this, labels[n], WHITE, MUTED, false);
            b.setCompoundDrawablePadding(dp(this, 1));
            tabs[n] = b;
            navigation.addView(b, new LinearLayout.LayoutParams(0, -2, 1));
            b.setOnClickListener(v -> selectPage(index));
        }
    }
    private void selectPage(int tab) {
        if (chat != null && !chatFailed) syncKeepworkTokenFromChat(chat, chat.getUrl(), null);
        active = tab >= WORK && tab <= GALLERY ? tab : WORK;
        hideKeyboard();
        View selected = workspace;
        if (active == CHAT_TAB) {
            if (chat == null) createChat();
            selected = chatPage;
        } else if (active == GALLERY) {
            if (gallery == null) createGallery();
            selected = gallery;
        }
        for (int i = 0; i < pages.getChildCount(); i++) {
            View p = pages.getChildAt(i);
            p.setVisibility(p == selected ? View.VISIBLE : View.GONE);
        }
        for (int i = 0; i < tabs.length; i++) {
            Button b = tabs[i];
            boolean chosen = i == active;
            int color = chosen ? GREEN : MUTED;
            b.setSelected(chosen);
            b.setTextColor(color);
            b.setBackgroundTintList(null);
            b.setBackground(new android.graphics.drawable.RippleDrawable(
                    android.content.res.ColorStateList.valueOf(0x22245548), surface(this, chosen ? MINT : WHITE, 12, false), null));
            Drawable glyph = getDrawable(icons[i]).mutate();
            glyph.setTint(color);
            b.setCompoundDrawablesWithIntrinsicBounds(null, glyph, null, null);
        }
        syncChrome();
    }
    private void syncChrome() {
        if (navigation == null) return;
        navigation.setVisibility(keyboard ? View.GONE : View.VISIBLE);
        pet.setVisibility(keyboard || active == GALLERY ? View.GONE : View.VISIBLE);
    }

    @SuppressLint("SetJavaScriptEnabled")
    private void createChat() {
        chatPage = new FrameLayout(this);
        pages.addView(chatPage);
        chat = new WebView(this);
        chatPage.addView(chat);
        chat.setVisibility(View.INVISIBLE);
        chatLoading = new ProgressBar(this);
        chatLoading.setContentDescription("正在连接" + BuildConfig.BRAND_DISPLAY_NAME);
        chatPage.addView(chatLoading, new FrameLayout.LayoutParams(dp(this, 32), dp(this, 32), Gravity.CENTER));
        WebSettings settings = chat.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setUseWideViewPort(true);
        chatError = new LinearLayout(this);
        chatError.setOrientation(LinearLayout.VERTICAL);
        chatError.setGravity(Gravity.CENTER);
        chatError.setBackgroundColor(PAPER);
        pad(chatError, 24, 16);
        chatError.addView(text(this, "暂时无法连接" + BuildConfig.BRAND_DISPLAY_NAME, 21, INK, true));
        TextView hint = text(this, "检查网络后可以重新连接。", 15, MUTED, false);
        pad(hint, 0, 12);
        chatError.addView(hint);
        Button retry = button(this, "重新连接", GREEN, WHITE, false);
        retry.setOnClickListener(v -> chat.loadUrl(CHAT));
        chatError.addView(retry);
        chatError.setVisibility(View.GONE);
        chatPage.addView(chatError);
        bridge = new ChatWorkspaceBridge(this, chat, pet, this::rearmStandby);
        chat.setWebChromeClient(new WebChromeClient() {
            @Override
            public void onPermissionRequest(PermissionRequest request) {
                if (request == null) return;
                Uri origin = request.getOrigin();
                String originStr = origin == null ? "" : origin.toString();
                while (originStr.endsWith("/")) originStr = originStr.substring(0, originStr.length() - 1);
                if (!BuildConfig.CHAT_ORIGIN.equalsIgnoreCase(originStr)) {
                    request.deny();
                    return;
                }
                List<String> granted = new ArrayList<>();
                for (String res : request.getResources()) {
                    if (PermissionRequest.RESOURCE_AUDIO_CAPTURE.equals(res)
                            && checkSelfPermission(android.Manifest.permission.RECORD_AUDIO)
                            == android.content.pm.PackageManager.PERMISSION_GRANTED) {
                        granted.add(res);
                    }
                }
                if (granted.isEmpty()) request.deny();
                else request.grant(granted.toArray(new String[0]));
            }
        });
        chat.setWebViewClient(new WebViewClient() {
            @Override public void onPageStarted(WebView view, String url, android.graphics.Bitmap icon) {
                bridge.reset();
                chatFailed = false;
                chat.setVisibility(View.INVISIBLE);
                chatLoading.setVisibility(View.VISIBLE);
                chatError.setVisibility(View.GONE);
            }
            @Override public void onPageFinished(WebView view, String url) {
                if (!chatFailed && url.equals(view.getUrl())) bridge.attach(url, () -> {
                    chat.setVisibility(View.VISIBLE);
                    chatLoading.setVisibility(View.GONE);
                    syncKeepworkTokenFromChat(view, url, null);
                    view.postDelayed(() -> syncKeepworkTokenFromChat(view, view.getUrl(), null), 2500L);
                }, MainActivity.this::displayChatError);
            }
            @Override public void onReceivedError(WebView view, WebResourceRequest req, WebResourceError error) {
                if (req.isForMainFrame()) displayChatError();
            }
            @Override public void onReceivedHttpError(WebView view, WebResourceRequest req, WebResourceResponse response) {
                if (req.isForMainFrame() && response.getStatusCode() >= 400) displayChatError();
            }
            @Override public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest req) {
                if (ChatSurface.blocked(req.getUrl())) return failed();
                if (req.isForMainFrame() && !SceneCache.chatAllowed(req.getUrl().toString())) return failed();
                return super.shouldInterceptRequest(view, req);
            }
            @Override public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest req) {
                if (ChatSurface.blocked(req.getUrl())) return true;
                if (!req.isForMainFrame()) return !"https".equals(req.getUrl().getScheme());
                return !SceneCache.chatAllowed(req.getUrl().toString());
            }
        });
        if (SceneCache.chatAllowed(CHAT)) chat.loadUrl(CHAT);
    }
    private void openRealtimeVoice() {
        Runnable launch = () -> startActivity(new android.content.Intent(this, VoiceInputActivity.class));
        if (chat != null && !chatFailed) {
            syncKeepworkTokenFromChat(chat, chat.getUrl(), launch);
        } else {
            launch.run();
        }
    }
    private void syncKeepworkTokenFromChat(WebView view, String currentUrl, Runnable onDone) {
        if (view == null || currentUrl == null || !currentUrl.startsWith(BuildConfig.CHAT_ORIGIN)) {
            if (onDone != null) onDone.run();
            return;
        }
        view.evaluateJavascript(
                "(function(){try{return window.localStorage.getItem('token')||'';}catch(e){return '';}})()",
                raw -> {
                    if (raw != null && !raw.isEmpty() && !"null".equals(raw) && !"\"\"".equals(raw)) {
                        try {
                            String decoded = new org.json.JSONArray("[" + raw + "]").optString(0, "").trim();
                            if (decoded.length() >= 16) {
                                new RelayStore(MainActivity.this).saveKeepworkToken(decoded);
                            }
                        } catch (Exception ignored) {
                        }
                    }
                    if (onDone != null) onDone.run();
                });
    }
    private void displayChatError() {
        chatFailed = true;
        chatLoading.setVisibility(View.GONE);
        chatError.setVisibility(View.VISIBLE);
    }
    @SuppressLint("SetJavaScriptEnabled")
    private void createGallery() {
        gallery = new WebView(this);
        gallery.getSettings().setJavaScriptEnabled(true);
        gallery.getSettings().setAllowFileAccess(false);
        gallery.getSettings().setAllowContentAccess(false);
        gallery.getSettings().setCacheMode(WebSettings.LOAD_NO_CACHE);
        gallery.setWebViewClient(new WebViewClient() {
            @Override public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest r) { return true; }
            @Override public WebResourceResponse shouldInterceptRequest(WebView v, WebResourceRequest req) {
                Uri uri = req.getUrl();
                String path = uri.getPath();
                try {
                    if (!"GET".equals(req.getMethod()) || !"https".equals(uri.getScheme()) || !"pet-cache.baifan.invalid".equals(uri.getAuthority())) return failed();
                    if ("/index.html".equals(path)) return new WebResourceResponse("text/html", "UTF-8", getAssets().open("docs/work-actions.html"));
                    if (path != null && path.matches("/scenes/[a-f0-9]{64}\\.webp"))
                        return new WebResourceResponse("image/webp", null, cache.open(path.substring(8, 72)));
                } catch (IOException ignored) {}
                return failed();
            }
        });
        pages.addView(gallery);
        gallery.loadUrl(LOCAL + "/index.html?role=" + Uri.encode(pet.role()));
    }
    private static WebResourceResponse failed() {
        return new WebResourceResponse("text/plain", "UTF-8", 503, "Unavailable", Collections.singletonMap("Cache-Control","no-store"), new ByteArrayInputStream(new byte[0]));
    }
    @Override protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putInt("tab", active);
        state.putBoolean("changingRole", picker != null);
    }
    private void rearmStandby() {
        if (standby != null) standby.arm(resumed && !touching && hasWindowFocus() && shell != null && picker == null);
    }
    @Override public boolean dispatchTouchEvent(android.view.MotionEvent event) {
        int action = event.getActionMasked();
        if (action == android.view.MotionEvent.ACTION_DOWN) touching = true;
        if (action == android.view.MotionEvent.ACTION_UP || action == android.view.MotionEvent.ACTION_CANCEL) {
            touching = false;
            rearmStandby();
        }
        return super.dispatchTouchEvent(event);
    }
    @Override public void onUserInteraction() {
        super.onUserInteraction();
        rearmStandby();
    }
    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        rearmStandby();
    }
    @Override protected void onPause() {
        if (chat != null && !chatFailed) syncKeepworkTokenFromChat(chat, chat.getUrl(), null);
        resumed = false;
        touching = false;
        rearmStandby();
        if (pet != null) pet.visibleToUser(false);
        super.onPause();
    }
    @Override protected void onNewIntent(android.content.Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        if (standby != null && intent != null && intent.getBooleanExtra("openRemoteSettings", false)) {
            standby.remoteSettings();
        }
    }
    @Override public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (standby != null) standby.onPermissionsResult(requestCode, grantResults);
    }
    @Override protected void onResume() {
        super.onResume();
        resumed = true;
        if (standby != null) standby.foreground();
        if (workspace != null) workspace.syncOverlayButton();
        if (pet != null) pet.visibleToUser(true);
        rearmStandby();
        AppIconManager.syncRemoteAsync(this, false, null);
    }
    @Override protected void onStop() {
        super.onStop();
        AppIconManager.applyPendingIfNeeded(this);
    }
    @Override protected void onDestroy() {
        if (standby != null) standby.close();
        if (pet != null) pet.close();
        if (bridge != null) bridge.close();
        if (workspace != null) workspace.close();
        if (pages != null) pages.removeAllViews();
        if (chat != null) {chatPage.removeView(chat); chat.destroy();}
        if (gallery != null) gallery.destroy();
        super.onDestroy();
    }
    @Override public void onBackPressed() {
        if (standby != null && standby.restoreLocal()) return;
        if (picker != null && shell != null) dismissPicker();
        else if (picker == null && active == CHAT_TAB && chat != null && chat.canGoBack() && !chatFailed) chat.goBack();
        else if (picker == null && active != WORK) selectPage(WORK);
        else super.onBackPressed();
    }
}
