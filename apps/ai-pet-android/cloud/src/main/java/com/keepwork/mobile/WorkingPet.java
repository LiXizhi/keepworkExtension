package com.keepwork.mobile;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.View;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.Locale;
import java.util.Map;

import static com.keepwork.mobile.CompanionPicker.EDGE;
import static com.keepwork.mobile.CompanionPicker.GREEN;
import static com.keepwork.mobile.CompanionPicker.INK;
import static com.keepwork.mobile.CompanionPicker.MUTED;
import static com.keepwork.mobile.CompanionPicker.Role;
import static com.keepwork.mobile.CompanionPicker.WHITE;
import static com.keepwork.mobile.CompanionPicker.dp;
import static com.keepwork.mobile.CompanionPicker.shape;
import static com.keepwork.mobile.CompanionPicker.text;

/**
 * Work companion banner above Workspace and Chat.
 * Powered by PetAnimView (L0 procedural motion + L1 7 core poses + L2 900 cloud scenes).
 */
final class WorkingPet extends LinearLayout {
    private static native byte[] scene(byte[] query);
    static { System.loadLibrary("keepwork_mobile"); }

    private final Activity activity;
    private final SharedPreferences prefs;
    private final SceneCache cache;
    private final PetAnimView anim;
    private final TextView choose;
    private final TextView status;
    private final Handler main = new Handler(Looper.getMainLooper());
    private String role;
    private String retry = null;
    private long lastTask;
    private boolean foreground = true;
    private int tapIndex;
    private static final String[] DRAGON_TAPS = {
            "click_wave", "click_happy", "click_shy", "click_tickle", "high_five", "finger_heart"
    };

    private static final String[] FISH_TAPS = {
            "tap_glass", "tail_splash", "whale_bubbles", "click_tickle", "maid_curtsy", "click_wave"
    };

    private final Runnable returnToIdleTask;

    WorkingPet(Activity activity, SceneCache cache, Runnable onChangeRole) {
        super(activity);
        this.activity = activity;
        this.cache = cache;
        prefs = activity.getSharedPreferences("working-pet", 0);
        String stored = prefs.getString("role", "");
        role = Role.find(stored) == null ? "" : stored;

        setGravity(Gravity.CENTER_VERTICAL);
        setBackground(shape(activity, 0xFFEEF2EB, 16, EDGE, 1));
        setPadding(dp(activity, 8), dp(activity, 4), dp(activity, 8), dp(activity, 4));

        int size = dp(activity, PetStandby.PET_SIZE_DP);
        anim = new PetAnimView(activity, cache);
        addView(anim, new LayoutParams(size, size));

        LinearLayout panel = new LinearLayout(activity);
        panel.setOrientation(VERTICAL);
        panel.setGravity(Gravity.CENTER_VERTICAL);
        panel.setMinimumHeight(dp(activity, 48));
        panel.setPadding(dp(activity, 8), 0, dp(activity, 4), 0);
        addView(panel, new LayoutParams(0, -2, 1));

        choose = text(activity, "", 16, INK, true);
        panel.addView(choose);
        status = text(activity, "", 12, MUTED, false);
        panel.addView(status);
        returnToIdleTask = () -> {
            if (!role.isEmpty() && foreground) {
                anim.setState(PetState.IDLE);
                Role selected = Role.find(role);
                if (selected != null && retry == null) status.setText(selected.focus);
            }
        };
        panel.setFocusable(true);
        panel.setOnClickListener(v -> onChangeRole.run());
        status.setAccessibilityLiveRegion(ACCESSIBILITY_LIVE_REGION_POLITE);

        Button select = new Button(activity);
        select.setAllCaps(false);
        select.setText("选择动作");
        select.setTextSize(14);
        select.setMinWidth(0);
        select.setMinimumWidth(0);
        select.setMinHeight(dp(activity, 48));
        select.setTextColor(GREEN);
        select.setPadding(dp(activity, 10), 0, dp(activity, 10), 0);
        select.setBackground(shape(activity, WHITE, 12, EDGE, 1));
        addView(select, new LayoutParams(-2, -2));
        select.setOnClickListener(v -> chooseAction());

        anim.setOnClickListener(v -> {
            if (retry != null) {
                play(retry, null);
            } else if (anim.isPlayingScene()) {
                anim.replay();
            } else if (role.isEmpty()) {
                onChangeRole.run();
            } else {
                // Playful tap feedback when idle.
                main.removeCallbacks(returnToIdleTask);
                if (anim.motionPack() != null) {
                    String[] taps = anim.motionPack() == MotionPack.FISH ? FISH_TAPS : DRAGON_TAPS;
                    String id = taps[tapIndex];
                    tapIndex = (tapIndex + 1) % taps.length;
                    anim.playBundled(id, PetState.HAPPY, false, () -> main.post(returnToIdleTask));
                    return;
                }
                anim.setState(PetState.HAPPY);
                main.postDelayed(returnToIdleTask, 2800L);
            }
        });
        syncRole();
    }

    static String queryScene(JSONObject obj) {
        byte[] bytes = scene(obj.toString().getBytes(StandardCharsets.UTF_8));
        return bytes == null ? null : new String(bytes, StandardCharsets.UTF_8);
    }

    private static String query(JSONObject obj) {
        return queryScene(obj);
    }

    String role() {
        return role;
    }

    SceneCache cache() {
        return cache;
    }

    void setRole(String id) {
        if (Role.find(id) == null) throw new IllegalArgumentException("Unknown companion");
        if (role.equals(id)) return;
        main.removeCallbacks(returnToIdleTask);
        role = id;
        tapIndex = 0;
        prefs.edit().putString("role", role).apply();
        retry = null;
        lastTask = 0;
        syncRole();
    }

    private void syncRole() {
        Role selected = Role.find(role);
        if (selected == null) return;
        choose.setText(selected.name + "  ⌄");
        status.setText(selected.focus);
        ((View) choose.getParent()).setContentDescription("更换工作宠物，当前" + selected.name);
        anim.setContentDescription("工作宠物 " + selected.name);
        anim.setRole(selected.id);
        anim.setState(PetState.IDLE);
    }

    private void chooseAction() {
        try {
            String json = query(new JSONObject().put("role", role).put("list", true));
            if (json == null) {
                status.setText("动作目录无法读取");
                return;
            }
            JSONArray list = new JSONArray(json);
            Map<String, String> ids = new LinkedHashMap<>();
            for (int i = 0; i < list.length(); i++) {
                JSONObject a = list.getJSONObject(i);
                ids.put(a.getString("label"), a.getString("id"));
            }
            LinearLayout column = new LinearLayout(activity);
            column.setOrientation(VERTICAL);
            column.setPadding(dp(activity, 16), dp(activity, 6), dp(activity, 16), 0);
            EditText search = new EditText(activity);
            search.setSingleLine();
            search.setHint("搜索动作名称");
            column.addView(search);
            ListView choices = new ListView(activity);
            column.addView(choices, new LayoutParams(-1, 0, 1));
            ArrayList<String> labels = new ArrayList<>(ids.keySet());
            ArrayAdapter<String> adapter = new ArrayAdapter<>(
                    activity, android.R.layout.simple_list_item_1, new ArrayList<>(labels));
            choices.setAdapter(adapter);
            TextView empty = text(activity, "没有匹配的动作", 14, MUTED, false);
            empty.setGravity(Gravity.CENTER);
            column.addView(empty, new LayoutParams(-1, dp(activity, 64)));
            choices.setEmptyView(empty);
            search.addTextChangedListener(new TextWatcher() {
                public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
                public void afterTextChanged(Editable s) {}
                public void onTextChanged(CharSequence s, int start, int before, int count) {
                    String term = s.toString().trim().toLowerCase(Locale.ROOT);
                    adapter.setNotifyOnChange(false);
                    adapter.clear();
                    for (String label : labels) {
                        if (label.contains(term) || ids.get(label).contains(term)) adapter.add(label);
                    }
                    adapter.notifyDataSetChanged();
                }
            });
            AlertDialog dialog = new AlertDialog.Builder(activity)
                    .setTitle("选择工作动作")
                    .setView(column)
                    .setNegativeButton("取消", null)
                    .create();
            choices.setOnItemClickListener((parent, item, index, itemId) -> {
                dialog.dismiss();
                play(ids.get(adapter.getItem(index)), null);
            });
            column.setFocusableInTouchMode(true);
            column.requestFocus();
            dialog.show();
            android.view.Window window = dialog.getWindow();
            if (window != null) {
                window.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
                window.setLayout(-1, -1);
            }
        } catch (JSONException e) {
            status.setText("动作目录无法读取");
        }
    }

    void task(String textValue) {
        if (textValue != null && !textValue.isEmpty()) play(null, textValue);
    }

    void chatTool(String name) {
        if (SystemClock.uptimeMillis() - lastTask >= 6000) tool(name);
    }

    void tool(String name) {
        String action;
        switch (name) {
            case "write_file": action = "writing"; break;
            case "read_file":
            case "grep_files":
            case "workspace_list": action = "research"; break;
            default: return;
        }
        play(action, null);
    }

    private void play(String id, String task) {
        if (role.isEmpty() || !foreground) return;
        try {
            JSONObject request = new JSONObject().put("role", role);
            if (id != null) request.put("action", id);
            else request.put("task", task.substring(0, Math.min(task.length(), 2048)));
            String raw = query(request);
            if (raw == null) {
                // Unclassified prompt still transitions into active thinking animation.
                main.removeCallbacks(returnToIdleTask);
                anim.setState(PetState.THINKING);
                status.setText("思考中…");
                main.postDelayed(returnToIdleTask, 6000L);
                return;
            }
            JSONObject action = new JSONObject(raw);
            String hash = action.getString("sha256");
            String label = action.getString("label");
            String slug = action.getString("id");
            if (task != null) lastTask = SystemClock.uptimeMillis();
            retry = null;
            main.removeCallbacks(returnToIdleTask);

            anim.playScene(slug, hash, label, false, new PetAnimView.LoadCallback() {
                @Override
                public void onLoading(String name) {
                    status.setText("正在读取 · " + name);
                }

                @Override
                public void onReady(String name, boolean animatedWebp) {
                    retry = null;
                    status.setText(name + (animatedWebp ? " · 动图 6 秒" : " · 6 秒"));
                    anim.setContentDescription("重播" + name);
                    main.removeCallbacks(returnToIdleTask);
                    main.postDelayed(returnToIdleTask, 6400L);
                }

                @Override
                public void onFailed(String name, String reason) {
                    retry = slug;
                    status.setText(name + " · 点头像重试");
                    anim.setContentDescription("重试下载" + name);
                }
            });
        } catch (JSONException e) {
            status.setText("动作目录无法读取");
        }
    }

    void visibleToUser(boolean value) {
        foreground = value;
        anim.setAnimVisible(value);
    }

    void close() {
        main.removeCallbacks(returnToIdleTask);
        anim.destroy();
    }
}
