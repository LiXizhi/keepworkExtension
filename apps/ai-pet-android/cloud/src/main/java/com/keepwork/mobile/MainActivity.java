package com.keepwork.mobile;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Context;
import android.graphics.Rect;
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
import java.lang.ref.WeakReference;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import static com.keepwork.mobile.PhoneUi.*;
import static com.keepwork.mobile.CompanionNavigation.*;

public final class MainActivity extends Activity {
    private static WeakReference<MainActivity> foreground = new WeakReference<>(null);
    private static final String LOCAL_HOST = "pet-cache.keepwork.invalid";
    private static final String LOCAL = "https://" + LOCAL_HOST;
    private static final String CHAT = BuildConfig.CHAT_URL;
    private LinearLayout childHeader;
    private TextView childTitle;
    private final Login login = new Login();
    private final Runnable loginPoll = this::pollLogin;
    private CompanionHome companion;
    private int previous = HOME;
    private long tokenRead, visibleRead, document, stageAdmission;
    private FrameLayout root, pages, chatPage;
    private LinearLayout shell, chatError, galleryPage;
    private boolean previewOpen;
    private View picker;
    private WebView chat, gallery;
    private final String webMicOwner = "chat-" + java.util.UUID.randomUUID();
    private boolean webMicGranted, retiringWebMic;
    private String webMicIdentity;
    private String pendingChatDraftJson, pendingChatUrl, pendingChatIdentity;
    private ProgressBar chatLoading;
    private SceneCache cache;
    private WorkingPet pet;
    private WorkspacePane workspace;
    private ChatWorkspaceBridge bridge;
    private int active = HOME;
    private boolean keyboard, chatFailed, resumed;
    private PetStandby standby;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        root = new FrameLayout(this);
        root.setBackgroundColor(RiceUi.PAPER);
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
        if (pet.role().isEmpty()) pet.setRole("gpt");
        buildShell();
        int initial = state == null ? HOME : route(state.getInt("tab", HOME));
        if (state != null) previous = parentPage(state.getInt("parent", HOME));
        if (state == null && handleRoute(getIntent())) return;
        selectPage(initial);
        if (state != null && state.getBoolean("changingRole")) openPicker();
    }

    private boolean handleRoute(android.content.Intent intent) {
        if (intent == null) return false;
        if (intent.getBooleanExtra("openCompanionLogin", false)) {
            if (intent.hasExtra("loginSelection")) {
                CompanionSession session = CompanionSession.get(this);
                long epoch = intent.getLongExtra("loginSelection", -1);
                if (!session.currentSelection(epoch, session.target.key)) {
                    selectPage(HOME);
                    session.notice("目标已变化，请重新核对");
                    return true;
                }
            }
            beginLogin(intent.getBooleanExtra("fromOverlay", false));
        } else if (intent.getBooleanExtra("openRemoteSettings", false)) {
            selectPage(HOME);
            root.post(standby::remoteSettings);
        } else if (intent.getBooleanExtra("openCompanionChat", false)) {
            selectPage(CHAT_TAB);
        } else if (intent.getBooleanExtra("openCompanionTasks", false)) {
            openTasks();
        } else if (intent.getBooleanExtra("openCompanionStage", false)) {
            selectPage(HOME);
        } else return false;
        return true;
    }

    void beginLogin(boolean overlay) {
        String key = CompanionSession.get(this).target.key;
        login.begin(key, overlay);
        selectPage(CHAT_TAB);
        pollLogin();
    }
    private void pollLogin() {
        root.removeCallbacks(loginPoll);
        if (!login.pending() || !resumed || active != CHAT_TAB || chat == null) return;
        if (!chatFailed && chat.isShown()) syncKeepworkTokenFromChat(chat, chat.getUrl(), null);
        root.postDelayed(loginPoll, 1500L);
    }

    void openTasks() {
        companion.open(companion.stage.surface::showComputer);
    }
    void openAccount() {
        if (!companion.session.signedIn()) { beginLogin(false); return; }
        new android.app.AlertDialog.Builder(this).setTitle(BuildConfig.BRAND_DISPLAY_NAME)
                .setMessage("在受信网页的账号菜单中退出或切换账号。退出会结束语音，电脑配对与本机文件保留。")
                .setPositiveButton("打开账号页面", (d,w) -> selectPage(CHAT_TAB))
                .setNegativeButton("取消", null).show();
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
        keyboard = visible;
        if (companion != null) companion.keyboardVisible(visible);
        if (pet != null) pet.setVisibility(active == WORK && !visible ? View.VISIBLE : View.GONE);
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
            if (changed && CompanionSession.current() != null && CompanionSession.current().calling()) {
                String voice = CompanionSession.current().voiceKey;
                new android.app.AlertDialog.Builder(this).setTitle("结束通话并更换伙伴？")
                        .setPositiveButton("结束并切换", (d,w) -> {
                            if (!voice.equals(CompanionSession.current().voiceKey)) return;
                            CompanionSession.current().hangup();
                            applyRole(id, true);
                        }).setNegativeButton("取消", null).show();
                return;
            }
            applyRole(id, changed);
        });
        root.addView(picker);
    }
    void syncSavedRole() {
        String id = getSharedPreferences("working-pet", MODE_PRIVATE).getString("role", "gpt");
        if (pet == null || id.equals(pet.role()) || CompanionPicker.Role.find(id) == null) return;
        pet.setRole(id);
        if (gallery != null) gallery.evaluateJavascript(
                "window.selectCompanion && window.selectCompanion(" + JSONObject.quote(id) + ")", null);
    }
    private void applyRole(String id, boolean changed) {
            pet.setRole(id);
            PetOverlayService.syncRole(this, id);
            getSharedPreferences("working-pet", MODE_PRIVATE).edit().putBoolean("confirmed-on-phone", true).apply();
            dismissPicker();
            if (shell == null) {
                buildShell();
                selectPage(WORK);
            } else if (changed && gallery != null) {
                gallery.evaluateJavascript("window.selectCompanion && window.selectCompanion(" + JSONObject.quote(id) + ")", null);
            }
    }
    private void dismissPicker() {
        root.removeView(picker);
        picker = null;
        if (shell != null) shell.setVisibility(View.VISIBLE);
    }
    private void buildShell() {
        shell = new LinearLayout(this);
        shell.setOrientation(LinearLayout.VERTICAL);
        shell.setBackgroundColor(RiceUi.PAPER);
        root.addView(shell);
        pet.setVisibility(View.GONE);
        childHeader = RiceUi.bar(this);
        childHeader.addView(RiceUi.circle(this, "back", "返回", this::onBackPressed));
        childTitle = RiceUi.title(this, "");
        childHeader.addView(childTitle, new LinearLayout.LayoutParams(0, -2, 1));
        childHeader.addView(new View(this), dp(this, 48), 1);
        shell.addView(childHeader);
        shell.addView(pet, new LinearLayout.LayoutParams(-1, -2));
        pages = new FrameLayout(this);
        shell.addView(pages, new LinearLayout.LayoutParams(-1, 0, 1));
        workspace = new WorkspacePane(this, () -> selectPage(CHAT_TAB), pet,
                standby::toggleOverlay, standby::remoteSettings, standby::settings,
                this::openRealtimeVoice);
        pages.addView(workspace);
        companion = new CompanionHome(this, standby);
        pages.addView(companion.home);
        pages.addView(companion.historyPage);
        pages.addView(companion.profilePage);
        pages.addView(companion.basePage);
        pages.addView(companion.cityPage);
        shell.addView(companion.returnBar);
        shell.addView(companion.tabs, new LinearLayout.LayoutParams(-1, -2));
    }
    void selectPage(int tab) { selectPage(tab, false); }

    private void selectPage(int tab, boolean loginCompleted) {
        if (tab == CHAT_TAB) PhoneScreenService.stopSharing();
        ++stageAdmission;
        boolean cancelLogin = tab != CHAT_TAB && login.pending();
        if (cancelLogin) login.cancel();
        if (cancelLogin || loginCompleted) root.removeCallbacks(loginPoll);
        if (tab == CHAT_TAB || tab == GALLERY) previous = parentPage(active == CHAT_TAB || active == GALLERY ? previous : active);
        if (tab != CHAT_TAB) retireWebMicrophone();
        // Only an ordinary visible account page needs a final read (including explicit logout).
        if (!cancelLogin && !loginCompleted && active == CHAT_TAB && chat != null && !chatFailed)
            syncKeepworkTokenFromChat(chat, chat.getUrl(), null);
        active = route(tab);
        hideKeyboard();
        View selected = workspace;
        if (companion != null) {
            companion.route(active);
            if (active == HOME) selected = companion.home;
            if (active == BASE) selected = companion.basePage;
            if (active == CITY) selected = companion.cityPage;
            if (active == HISTORY) selected = companion.historyPage;
            if (active == PROFILE) selected = companion.profilePage;
        }
        if (active == CHAT_TAB) {
            if (chat == null) createChat();
            selected = chatPage;
        } else if (active == GALLERY) {
            if (gallery == null) createGallery();
            selected = galleryPage;
        }
        for (int i = 0; i < pages.getChildCount(); i++) {
            View p = pages.getChildAt(i);
            p.setVisibility(p == selected ? View.VISIBLE : View.GONE);
        }
        boolean child = active == WORK || active == CHAT_TAB || active == GALLERY;
        childHeader.setVisibility(child ? View.VISIBLE : View.GONE);
        // Keep the per-role action browser and replay controls in local files.
        pet.setVisibility(active == WORK && !keyboard ? View.VISIBLE : View.GONE);
        if (child) childTitle.setText(active == WORK ? "本机文件" : active == GALLERY ? "动作图册" : "网页聊天");
        if (resumed && voicePage() && picker == null) VoiceWarmup.hint(this);
    }
    private boolean trustedChatDocument(String url) {
        if (url == null || !SceneCache.chatAllowed(url)) return false;
        Uri uri = Uri.parse(url);
        String path = uri.getEncodedPath();
        return "https".equals(uri.getScheme()) && BuildConfig.CHAT_AUTHORITY.equals(uri.getEncodedAuthority())
                && (BuildConfig.CHAT_PATH.equals(path) || (BuildConfig.CHAT_PATH + "/").equals(path));
    }

    private String chatIdentity() {
        DoubaoRealtimeClient.RealtimeAuthProvider provider = DoubaoRealtimeClient.activeAuthProvider();
        return ConversationTimeline.digest(provider.providerId(), provider.resolveToken(this));
    }

    // A granted WebRTC stream cannot be revoked via PermissionRequest.deny().
    // Unload that document only, saving the unsent text in memory until it reloads.
    private void retireWebMicrophone() {
        if (!webMicGranted || retiringWebMic || chat == null) return;
        clearChatDraft();
        retiringWebMic = true;
        WebExit exit = new WebExit();
        webExit = exit;
        // A stalled renderer may never deliver an evaluateJavascript callback.
        root.postDelayed(exit, 1500L);
        readRetiringDraft(exit, 3);
    }

    private WebExit webExit;
    private WebExit draftOwner;

    private final class WebExit implements Runnable {
        boolean committed, bridgeReady, restoring;
        final long page = document;
        final CompanionSession session = companion == null ? null : companion.session;
        final long epoch = session == null ? 0 : session.selectionEpoch();
        final String target = session == null ? null : session.target.key;

        boolean sameTarget() {
            return session == (companion == null ? null : companion.session)
                    && (session == null || session.currentSelection(epoch, target));
        }

        boolean active() {
            return webExit == this && document == page && webMicGranted && retiringWebMic
                    && !isDestroyed() && chat != null;
        }

        @Override public void run() {
            if (draftOwner == this && restoring) {
                clearChatDraft();
                return;
            }
            if (!active()) return;
            cancelWebExit();
            // Keep the WebView owner until the new document actually commits.
            chat.reload();
        }
    }

    private void cancelWebExit() {
        if (webExit != null) root.removeCallbacks(webExit);
        webExit = null;
    }

    // Match ConversationTimeline.digest(provider, token). Only the digest crosses into the page.
    // If the first digest stalls, retry once halfway through the same eight-poll budget.
    // The restore probe contains no draft. Only a fresh native check can dispatch the
    // final synchronous write, and its one-shot guard belongs to this document alone.
    private String checkedDraftScript(String url, String identity, String key, boolean restore) {
        String provider = DoubaoRealtimeClient.activeAuthProvider().providerId();
        String action = restore
                ? "document[k+'Apply']=()=>{delete document[k+'Apply'];return same()};return 1;"
                : "const b=document.getElementById('chatInput');return b?('value' in b?b.value:b.isContentEditable?b.innerText:''):'';";
        return "(()=>{const here=()=>location.origin===" + JSONObject.quote(BuildConfig.CHAT_ORIGIN)
                + "&&location.href===" + JSONObject.quote(url) + ";if(!here())return false;"
                + "const login=()=>(localStorage.getItem('token')||'').trim(),token=login();"
                + "const same=()=>here()&&login()===token;"
                + "const apply=()=>{if(!here())return false;if(!same())return null;"
                + action + "};"
                + "const part=s=>{const a=new TextEncoder().encode(s),v=new Uint8Array(4+a.length);"
                + "new DataView(v.buffer).setUint32(0,a.length);v.set(a,4);return v};"
                + "const p=part(" + JSONObject.quote(provider) + "),t=part(token),data=new Uint8Array(p.length+t.length);"
                + "data.set(p);data.set(t,p.length);"
                + "const verify=()=>crypto.subtle.digest('SHA-256',data).then(buf=>"
                + "Array.from(new Uint8Array(buf),x=>x.toString(16).padStart(2,'0')).join('')==="
                + JSONObject.quote(identity) + "&&same());"
                + "const k=" + JSONObject.quote(key) + ";let ok,polls=0;"
                + "const check=()=>verify().then(v=>{if(ok===undefined)ok=v}).catch(()=>ok=false);check();"
                + "document[k]=()=>{if(ok===undefined){if(++polls===4&&same())check();return true}"
                + "delete document[k];return !here()?false:ok?apply():null};"
                + "setTimeout(()=>{delete document[k];delete document[k+'Apply']},3000);return true;"
                + "})()";
    }

    private void readRetiringDraft(WebExit exit, int retries) {
        if (!exit.active()) return;
        String url = chat.getUrl();
        if (!exit.sameTarget() || !trustedChatDocument(url) || !chatIdentity().equals(webMicIdentity)) {
            exit.run();
            return;
        }
        String key = "__draft_" + java.util.UUID.randomUUID();
        String read = checkedDraftScript(url, webMicIdentity, key, false);
        String poll = "document[" + JSONObject.quote(key) + "]?.()";
        sampleDraft(exit, url, retries, read, poll, 8);
    }

    private void sampleDraft(WebExit exit, String url, int retries, String script, String poll, int remaining) {
        if (!exit.active()) return;
        if (!chatIdentity().equals(webMicIdentity)) {
            exit.run();
            return;
        }
        chat.evaluateJavascript(script, draft -> {
            if (!exit.active()) return;
            if (chatIdentity().equals(webMicIdentity) && exit.sameTarget()) {
                if (!url.equals(chat.getUrl()) || "false".equals(draft)) {
                    if (retries > 1) {
                        readRetiringDraft(exit, retries - 1);
                        return;
                    }
                    // Let a burst of same-document history changes settle once. Only a
                    // fresh read of the final route may be used, never an earlier value.
                    if (retries == 1) {
                        chat.postDelayed(() -> readRetiringDraft(exit, 0), 100L);
                        return;
                    }
                } else if ("true".equals(draft) && remaining > 0) {
                    chat.postDelayed(() -> sampleDraft(exit, url, retries, poll, poll, remaining - 1), 50L);
                    return;
                } else if (draft != null && draft.startsWith("\"") && draft.length() > 2) {
                    draftOwner = exit;
                    pendingChatDraftJson = draft;
                    pendingChatUrl = url;
                    pendingChatIdentity = webMicIdentity;
                }
            }
            exit.run();
        });
    }

    private void clearChatDraft() {
        if (draftOwner != null) root.removeCallbacks(draftOwner);
        draftOwner = null;
        pendingChatDraftJson = pendingChatUrl = pendingChatIdentity = null;
    }

    private void releaseWebMicrophone() {
        cancelWebExit();
        webMicIdentity = null;
        webMicGranted = retiringWebMic = false;
        VoiceArbiter.shared().release(VoiceArbiter.Mode.WEB_CAPTURE, webMicOwner);
    }

    private void restoreChatDraft(String url, boolean committed) {
        WebExit owner = draftOwner;
        if (owner == null || owner.restoring || pendingChatDraftJson == null) return;
        // The bridge can finish before the WebView commits and releases its old capture.
        // Both signals must belong to the single document reloaded by this owner.
        if (document != owner.page + 1 || !pendingChatUrl.equals(url)) return;
        if (committed) owner.committed = true;
        else owner.bridgeReady = true;
        if (!owner.committed || !owner.bridgeReady) return;
        owner.restoring = true;
        root.postDelayed(owner, 1500L);
        String key = "__restore_" + java.util.UUID.randomUUID();
        checkRestore(owner, url, key, 8);
    }

    private boolean currentRestore(WebExit owner, String url) {
        return draftOwner == owner && document == owner.page + 1 && !isDestroyed()
                && !isFinishing() && chat != null && !chatFailed && !webMicGranted && !retiringWebMic
                && owner.sameTarget() && trustedChatDocument(url) && url.equals(pendingChatUrl)
                && url.equals(chat.getUrl()) && chatIdentity().equals(pendingChatIdentity);
    }

    private void checkRestore(WebExit owner, String url, String key, int remaining) {
        if (owner != draftOwner) return;
        if (!currentRestore(owner, url)) {
            clearChatDraft();
            return;
        }
        String script = remaining == 8 ? checkedDraftScript(url, pendingChatIdentity, key, true)
                : "document[" + JSONObject.quote(key) + "]?.()";
        chat.evaluateJavascript(script, status -> {
            if (owner != draftOwner) return;
            if (currentRestore(owner, url)) {
                if ("true".equals(status) && remaining > 0) {
                    chat.postDelayed(() -> checkRestore(owner, url, key, remaining - 1), 50L);
                    return;
                }
                if ("1".equals(status) && remaining < 8) {
                    String draft = pendingChatDraftJson;
                    clearChatDraft();
                    chat.evaluateJavascript("(()=>{if(!document[" + JSONObject.quote(key + "Apply")
                            + "]?.())return;const b=document.getElementById('chatInput');"
                            + "if(!b||b.readOnly||b.disabled||('value' in b?b.value:!b.isContentEditable||b.innerText))return;const t=" + draft
                            + ";if('value' in b)b.value=t;else b.innerText=t;"
                            + "b.dispatchEvent(new Event('input',{bubbles:true}));})()", null);
                    return;
                }
            }
            clearChatDraft();
        });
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
        bridge = new ChatWorkspaceBridge(this, chat, pet);
        chat.setWebChromeClient(new WebChromeClient() {
            @Override
            public void onPermissionRequest(PermissionRequest request) {
                if (request == null) return;
                Uri origin = request.getOrigin();
                String originStr = origin == null ? "" : origin.toString();
                while (originStr.endsWith("/")) originStr = originStr.substring(0, originStr.length() - 1);
                if (!BuildConfig.CHAT_ORIGIN.equalsIgnoreCase(originStr) || !trustedChatDocument(chat.getUrl())
                        || !resumed || !chat.isShown() || retiringWebMic || chatFailed) {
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
                if (granted.isEmpty() || !VoiceArbiter.shared().acquireWebCapture(
                        webMicOwner, MainActivity.this::retireWebMicrophone)) {
                    request.deny();
                    return;
                }
                if (!webMicGranted) webMicIdentity = chatIdentity();
                clearChatDraft();
                webMicGranted = true;
                request.grant(granted.toArray(new String[0]));
            }
        });
        chat.setWebViewClient(new WebViewClient() {
            @Override public void onPageStarted(WebView view, String url, android.graphics.Bitmap icon) {
                ++document;
                if (draftOwner != null && (document != draftOwner.page + 1 || !pendingChatUrl.equals(url)))
                    clearChatDraft();
                login.navigate();
                bridge.reset();
                chatFailed = false;
                chat.setVisibility(View.INVISIBLE);
                chatLoading.setVisibility(View.VISIBLE);
                chatError.setVisibility(View.GONE);
            }
            @Override public void onPageCommitVisible(WebView view, String url) {
                if (view != chat) return;
                releaseWebMicrophone();
                restoreChatDraft(url, true);
            }
            @Override public void onPageFinished(WebView view, String url) {
                long page = document;
                if (view == chat && !chatFailed && url.equals(view.getUrl())) bridge.attach(url, () -> {
                    if (view != chat || page != document || !url.equals(view.getUrl()) || chatFailed) return;
                    restoreChatDraft(url, false);
                    chat.setVisibility(View.VISIBLE);
                    chatLoading.setVisibility(View.GONE);
                    if (view.isShown()) syncKeepworkTokenFromChat(view, url, null);
                    view.postDelayed(() -> {
                        if (view == chat && page == document && !chatFailed && view.isShown())
                            syncKeepworkTokenFromChat(view, url, null);
                    }, 2500L);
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
    // A non-focusable overlay may sit on top of our own visible workspace.
    // Borrow it only for this synchronous gesture. A WebView can still be
    // syncing a new login even when its microphone has already been released.
    private boolean voicePage() {
        return active == WORK || active == HOME;
    }
    static MainActivity voiceOwner() {
        MainActivity a = foreground.get();
        if (a == null || a.isFinishing() || a.isDestroyed()) return null;
        boolean visible = a.voicePage() && a.picker == null && a.workspace != null
                && (a.workspace.isShown() || (a.companion != null && a.companion.home.isShown()));
        boolean web = a.chat != null || VoiceArbiter.shared().webCaptureOutstanding();
        return CompanionSession.canUseWorkspace(a.resumed, a.hasWindowFocus(), visible, web,
                a.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO)
                        == android.content.pm.PackageManager.PERMISSION_GRANTED) ? a : null;
    }

    void startStageVoice(long tapAt) {
        if (companion == null || !resumed || active != HOME || !hasWindowFocus()) return;
        CompanionSession session = companion.session;
        String target = session.target.key;
        long epoch = session.selectionEpoch();
        long admission = ++stageAdmission;
        Runnable launch = () -> {
            if (admission != stageAdmission || !resumed || active != HOME || !hasWindowFocus()
                    || isFinishing() || isDestroyed()) return;
            if (!session.currentSelection(epoch, target) || webMicGranted || retiringWebMic
                    || VoiceArbiter.shared().webCaptureOutstanding()) {
                session.notice("请核对账号和麦克风状态后重试");
                return;
            }
            session.start(this, session.voiceRequest(tapAt));
        };
        if (chat != null && !chatFailed) syncKeepworkTokenFromChat(chat, chat.getUrl(), launch);
        else launch.run();
    }

    private void openRealtimeVoice() {
        long tapAt = android.os.SystemClock.elapsedRealtime();
        VoiceWarmup.hint(this);
        Runnable launch = () -> {
            if (!resumed || isFinishing() || isDestroyed() || !hasWindowFocus() || active != WORK) return;
            boolean talk = !VoiceSessionService.isRunning();
            CompanionSession started = null;
            if (talk && voiceOwner() == this) {
                CompanionSession previous = CompanionSession.current();
                boolean hadCall = previous != null && previous.calling();
                talk = !CompanionSession.consumeWorkspaceTap(this, tapAt);
                CompanionSession sessions = CompanionSession.current();
                if (!hadCall && sessions.calling()) started = sessions;
            }
            // A failed sheet launch must never leave a newly requested call
            // running without its controls. Do not disturb a pre-existing call.
            if (!CompanionActivity.launch(this, talk, "", tapAt) && started != null) started.hangup();
        };
        if (chat != null && !chatFailed) {
            syncKeepworkTokenFromChat(chat, chat.getUrl(), CompanionActivity.guardWorkspaceTap(launch));
        } else {
            launch.run();
        }
    }
    private void syncKeepworkTokenFromChat(WebView view, String currentUrl, Runnable onDone) {
        if (view == null || view != chat || !trustedChatDocument(currentUrl)) {
            if (onDone != null) Toast.makeText(this, "请先完成网页登录再继续", Toast.LENGTH_SHORT).show();
            return;
        }
        boolean fromVisibleChat = resumed && active == CHAT_TAB && view.isShown();
        if (!fromVisibleChat && onDone == null) return;
        long navigationId = login.capture();
        long read = ++tokenRead;
        // A later hidden check must not suppress a visible account page's final login/logout.
        if (fromVisibleChat) visibleRead = read;
        String identity = chatIdentity();
        view.evaluateJavascript(
                "(()=>{try{if(location.href!==" + JSONObject.quote(currentUrl) + "||location.origin!==" + JSONObject.quote(BuildConfig.CHAT_ORIGIN) +
                        ")return null;return localStorage.getItem('token')||'';}catch(e){return null;}})()",
                raw -> {
                    if (view != chat || isDestroyed() || isFinishing() || chatFailed
                            || read != (fromVisibleChat ? visibleRead : tokenRead)
                            || !login.valid(navigationId) || !currentUrl.equals(view.getUrl())
                            || !trustedChatDocument(view.getUrl()) || !identity.equals(chatIdentity())) return;
                    if (raw == null || !raw.startsWith("\"")) return;
                    try {
                        String decoded = new org.json.JSONArray("[" + raw + "]").getString(0).trim();
                        if (!decoded.isEmpty() && decoded.length() < 16) return;
                        if (!resumed) return;
                        // Reject expired web results before they can overwrite a newer login.
                        if (!decoded.isEmpty() && CompanionSession.loginExpired(decoded)) {
                            if (onDone != null) Toast.makeText(this, "登录已过期，请重新登录", Toast.LENGTH_SHORT).show();
                            return;
                        }
                        RelayStore store = new RelayStore(MainActivity.this);
                        if (!fromVisibleChat) {
                            // A hidden document may confirm an unchanged identity, never replace or erase it.
                            if (onDone != null && !login.pending() && active != CHAT_TAB) {
                                if (decoded.equals(store.keepworkToken())) onDone.run();
                                else Toast.makeText(this, "请打开聊天页确认登录状态后重试", Toast.LENGTH_SHORT).show();
                            }
                            return;
                        }
                        if (active == CHAT_TAB ? !view.isShown() : login.pending()) return;
                        store.saveKeepworkToken(decoded);
                        if (!identity.equals(chatIdentity())) {
                            webMicIdentity = null;
                            clearChatDraft();
                        }
                        if (login.pending() && !decoded.isEmpty()) {
                            CompanionSession sessions = CompanionSession.get(this);
                            Login.Return destination = login.consume(navigationId, sessions.signedIn(),
                                    resumed && active == CHAT_TAB && chat.isShown(),
                                    PetOverlayService.isRunning() && android.provider.Settings.canDrawOverlays(this)
                                            && sessions.sameIdentity(), sessions.target.key);
                            if (destination != Login.Return.NONE) {
                                selectPage(HOME, true);
                                if (destination == Login.Return.OVERLAY) moveTaskToBack(true);
                                Toast.makeText(this, "已登录，请核对目标后点语音气泡", Toast.LENGTH_LONG).show();
                                return;
                            }
                        }
                        if (onDone != null && identity.equals(chatIdentity())) onDone.run();
                    } catch (org.json.JSONException ignored) {
                        // A malformed document response cannot admit a call.
                    }
                });
    }
    private void displayChatError() {
        login.navigate();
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
                    if (!"GET".equals(req.getMethod()) || !"https".equals(uri.getScheme()) || !LOCAL_HOST.equals(uri.getAuthority())) return failed();
                    if ("/index.html".equals(path)) return new WebResourceResponse("text/html", "UTF-8", getAssets().open("docs/work-actions.html"));
                    if (path != null && path.matches("/scenes/[a-f0-9]{64}\\.webp"))
                        return new WebResourceResponse("image/webp", null, cache.open(path.substring(8, 72)));
                } catch (IOException ignored) {}
                return failed();
            }
        });
        galleryPage = new LinearLayout(this);
        galleryPage.setOrientation(LinearLayout.VERTICAL);
        LinearLayout previews = new LinearLayout(this);
        pad(previews, 8, 5);
        for (MotionPack pack : MotionPack.values()) {
            String name = CompanionPicker.Role.find(pack.roleId).name;
            Button preview = button(this, name + "动作体验", MINT, GREEN, true);
            preview.setOnClickListener(v -> previewMotion(pack));
            LinearLayout.LayoutParams slot = new LinearLayout.LayoutParams(0, -2, 1);
            slot.setMargins(dp(this, 4), 0, dp(this, 4), 0);
            previews.addView(preview, slot);
        }
        galleryPage.addView(previews, new LinearLayout.LayoutParams(-1, -2));
        galleryPage.addView(gallery, new LinearLayout.LayoutParams(-1, 0, 1));
        pages.addView(galleryPage);
        gallery.loadUrl(LOCAL + "/index.html?role=" + Uri.encode(pet.role()));
    }
    void previewMotion() {
        MotionPack current = MotionPack.forRole(companion.session.target.role);
        previewMotion(current == null ? MotionPack.DRAGON : current);
    }
    private void previewMotion(MotionPack pack) {
        if (previewOpen || isFinishing() || isDestroyed()) return;
        if (VoiceSessionService.isRunning() || PhoneScreenService.active() != null) {
            Toast.makeText(this, "请先结束通话和屏幕共享，再体验离线动作", Toast.LENGTH_SHORT).show();
            return;
        }
        previewOpen = true;
        if (companion != null) companion.stage.previewVisible(true);
        DragonPreview.show(this, pack, () -> {
            previewOpen = false;
            if (companion != null && !isDestroyed()) companion.stage.previewVisible(false);
        });
    }
    private static WebResourceResponse failed() {
        return new WebResourceResponse("text/plain", "UTF-8", 503, "Unavailable", Collections.singletonMap("Cache-Control","no-store"), new ByteArrayInputStream(new byte[0]));
    }
    @Override protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putInt("tab", active);
        state.putInt("parent", previous);
        state.putBoolean("changingRole", picker != null);
    }
    boolean blocksStandby() {
        return previewOpen || keyboard || picker != null || login.pending() || active == CHAT_TAB
                || (workspace != null && workspace.dirty())
                || (companion != null && companion.blocksStandby());
    }
    @Override protected void onPause() {
        ++stageAdmission;
        if (foreground.get() == this) foreground.clear();
        retireWebMicrophone();
        visibleRead = ++tokenRead; // Invalidate pre-pause reads even if the callback arrives after resume.
        root.removeCallbacks(loginPoll);
        resumed = false;
        if (pet != null) pet.visibleToUser(false);
        super.onPause();
    }
    @Override protected void onNewIntent(android.content.Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        if (workspace != null) handleRoute(intent);
    }
    @Override public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (standby != null) standby.onPermissionsResult(requestCode, grantResults);
    }
    @Override protected void onResume() {
        super.onResume();
        resumed = true;
        if (companion != null) companion.visible(true);
        if (login.pending()) pollLogin();
        else if (active == CHAT_TAB && chat != null && !chatFailed)
            syncKeepworkTokenFromChat(chat, chat.getUrl(), null);
        foreground = new WeakReference<>(this);
        if (workspace != null && voicePage() && picker == null) VoiceWarmup.hint(this);
        syncSavedRole();
        if (standby != null) standby.foreground();
        if (workspace != null) workspace.syncOverlayButton();
        if (pet != null) pet.visibleToUser(true);
        AppIconManager.syncRemoteAsync(this, false, null);
    }
    @Override protected void onStop() {
        if (companion != null) companion.visible(false);
        super.onStop();
        AppIconManager.applyPendingIfNeeded(this);
    }
    @Override protected void onDestroy() {
        if (foreground.get() == this) foreground.clear();
        root.removeCallbacks(loginPoll);
        if (companion != null) companion.destroy();
        if (standby != null) standby.close();
        if (pet != null) pet.close();
        if (bridge != null) bridge.close();
        if (workspace != null) workspace.close();
        if (pages != null) pages.removeAllViews();
        if (chat != null) {chatPage.removeView(chat); chat.destroy(); chat = null;}
        releaseWebMicrophone();
        clearChatDraft();
        if (gallery != null) gallery.destroy();
        super.onDestroy();
    }
    @Override public void onBackPressed() {
        if (standby != null && standby.restoreLocal()) return;
        if (picker != null && shell != null) dismissPicker();
        else if (companion != null && active == HOME && companion.stage.back()) return;
        else if (login.pending()) selectPage(HOME);
        else if (picker == null && active == CHAT_TAB && chat != null && chat.canGoBack() && !chatFailed) chat.goBack();
        else if (active == CHAT_TAB || active == GALLERY) selectPage(previous);
        else if (active == WORK) selectPage(PROFILE);
        else if (picker == null && active != HOME) selectPage(HOME);
        else if (workspace != null && workspace.dirty()) workspace.confirmExit(this::finish);
        else super.onBackPressed();
    }
}
