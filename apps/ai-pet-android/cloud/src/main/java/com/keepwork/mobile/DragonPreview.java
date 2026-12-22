package com.keepwork.mobile;

import android.animation.ValueAnimator;
import android.app.Activity;
import android.app.Dialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.AssetManager;
import android.graphics.Insets;
import android.os.Build;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.widget.BaseAdapter;
import android.widget.Button;
import android.widget.GridView;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.Switch;
import android.widget.TextView;
import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

import static android.view.ViewGroup.LayoutParams.MATCH_PARENT;
import static android.view.ViewGroup.LayoutParams.WRAP_CONTENT;
import static com.keepwork.mobile.PhoneUi.*;

/** Standalone, local playback. No session, overlay, permissions or saved character changes. */
final class DragonPreview extends Dialog implements View.OnAttachStateChangeListener {
    private static final class Clip {
        final String id, label;
        final PetState state;
        Clip(String id, String label, PetState state) {
            this.id = id;
            this.label = label;
            this.state = state;
        }
    }

    private static final Clip INTERRUPT = new Clip("listen", "被打断", PetState.LISTENING);
    private static final Clip[] SCENES = {
        new Clip("click_wave", "打招呼", PetState.HAPPY),
        new Clip("listen", "倾听", PetState.LISTENING),
        new Clip("think", "思考", PetState.THINKING),
        new Clip("magnify", "看屏幕", PetState.THINKING),
        new Clip("talk_small", "讲解", PetState.SPEAKING),
        INTERRUPT,
        new Clip("work_wait", "等确认", PetState.WAITING_APPROVAL),
        new Clip("work_done", "完成", PetState.HAPPY),
        new Clip("work_error", "出错", PetState.ERROR),
        new Clip("sleepy", "休息", PetState.SLEEPING)
    };

    private static final Clip[] FISH_SCENES = {
        new Clip("click_wave", "打招呼", PetState.HAPPY),
        new Clip("listen", "倾听", PetState.LISTENING),
        new Clip("think", "思考", PetState.THINKING),
        new Clip("coding_desk", "敲代码", PetState.WORKING),
        new Clip("talk_small", "讲解", PetState.SPEAKING),
        INTERRUPT,
        new Clip("tail_splash", "轻拍鲸尾", PetState.HAPPY),
        new Clip("whale_bubbles", "鲸鱼吹泡泡", PetState.HAPPY),
        new Clip("maid_curtsy", "提裙礼", PetState.HAPPY),
        new Clip("sleep_loop", "安稳熟睡", PetState.SLEEPING)
    };

    private final MotionPack pack;
    private final Context c;
    private final View host;
    private final PetAnimView actor;
    private final DragonSound sound;
    private final Switch soundToggle;
    private final TextView caption;
    private final Button autoplay;
    private final LinearLayout tabs;
    private final HorizontalScrollView strip;
    private final GridView grid;
    private final List<List<Clip>> groups = new ArrayList<>();
    private final Tiles tiles = new Tiles();
    private int group, index, generation;
    private boolean playing, focused, closed;
    private final Runnable advance = () -> play((index + 1) % tiles.getCount(), true);

    static void show(Activity owner, MotionPack pack, Runnable onDismiss) {
        if (owner.isFinishing() || owner.isDestroyed()) return;
        DragonPreview preview = new DragonPreview(owner, pack);
        preview.setOnDismissListener(d -> onDismiss.run());
        preview.show();
    }

    private DragonPreview(Activity owner, MotionPack pack) {
        super(owner, R.style.PhoneTheme);
        this.pack = pack;
        setOwnerActivity(owner);
        host = owner.getWindow().getDecorView();
        c = getContext();
        LinearLayout root = column();
        root.setBackgroundResource(R.drawable.v5_jade);
        setContentView(root);
        Window window = getWindow();
        window.setLayout(MATCH_PARENT, MATCH_PARENT);
        window.getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR
                | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR);
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false);
            root.setOnApplyWindowInsetsListener((v, insets) -> {
                Insets safe = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                v.setPadding(safe.left, safe.top, safe.right, safe.bottom);
                return WindowInsets.CONSUMED;
            });
        }

        LinearLayout head = new LinearLayout(c);
        head.setGravity(Gravity.CENTER_VERTICAL);
        pad(head, 16, 9);
        LinearLayout title = column();
        title.addView(text(c, CompanionPicker.Role.find(pack.roleId).name + " · 动作体验", 21, INK, true));
        title.addView(text(c, "离线演示，无需开麦或共享屏幕", 13, MUTED, false));
        head.addView(title, new LinearLayout.LayoutParams(0, WRAP_CONTENT, 1));
        sound = new DragonSound(c);
        soundToggle = new Switch(c);
        soundToggle.setVisibility(View.GONE);
        head.addView(soundToggle);
        Button close = button(c, "关闭", 0xd9ffffff, GREEN, false);
        pad(close, 14, 4);
        close.setOnClickListener(v -> dismiss());
        head.addView(close);
        root.addView(head);

        LinearLayout body = new LinearLayout(c);
        body.setOrientation(LinearLayout.VERTICAL);
        root.addView(body, new LinearLayout.LayoutParams(MATCH_PARENT, 0, 1));
        LinearLayout stage = column();
        stage.setGravity(Gravity.CENTER_HORIZONTAL);
        actor = new PetAnimView(c, null);
        actor.setRole(pack.roleId);
        actor.setOnClickListener(v -> {
            actor.playTapBounce();
            if (tiles.getItem(index).state == PetState.SPEAKING) interrupt();
            else play(index, false);
        });
        stage.addView(actor, new LinearLayout.LayoutParams(MATCH_PARENT, 0, 1));
        caption = text(c, "", 14, GREEN, true);
        caption.setBackground(surface(c, 0xe6ffffff, 18, false));
        pad(caption, 14, 6);
        stage.addView(caption, WRAP_CONTENT, WRAP_CONTENT);
        LinearLayout controls = new LinearLayout(c);
        pad(controls, 12, 9);
        autoplay = control(controls, "连播", true, () -> {
            if (playing) stop();
            else play(index, true);
        });
        control(controls, "下一步", false, () -> play((index + 1) % tiles.getCount(), false));
        control(controls, "打断", false, this::interrupt);
        stage.addView(controls, MATCH_PARENT, WRAP_CONTENT);

        LinearLayout browser = column();
        browser.setBackground(surface(c, 0xf2f8f7f2, 24, false));
        pad(browser, 12, 8);
        strip = new HorizontalScrollView(c);
        strip.setHorizontalScrollBarEnabled(false);
        tabs = new LinearLayout(c);
        strip.addView(tabs);
        browser.addView(strip);
        grid = new GridView(c);
        grid.setColumnWidth(dp(c, Math.round(86 * c.getResources().getConfiguration().fontScale)));
        grid.setNumColumns(GridView.AUTO_FIT);
        grid.setVerticalSpacing(dp(c, 7));
        grid.setHorizontalSpacing(dp(c, 7));
        grid.setPadding(0, dp(c, 8), 0, 0);
        grid.setOnItemClickListener((parent, v, position, id) -> play(position, false));
        browser.addView(grid, MATCH_PARENT, MATCH_PARENT);

        // Measure the actual dialog, including multi-window and display cutouts.
        body.addView(stage, new LinearLayout.LayoutParams(MATCH_PARENT, 0, .56f));
        body.addView(browser, new LinearLayout.LayoutParams(MATCH_PARENT, 0, .44f));
        body.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            boolean wide = r - l > b - t && r - l >= dp(c, 520);
            if (wide == (body.getOrientation() == LinearLayout.HORIZONTAL)) return;
            body.setOrientation(wide ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);
            int w = wide ? 0 : MATCH_PARENT, h = wide ? MATCH_PARENT : 0;
            stage.setLayoutParams(new LinearLayout.LayoutParams(w, h, wide ? .48f : .56f));
            browser.setLayoutParams(new LinearLayout.LayoutParams(w, h, wide ? .52f : .44f));
        });

        if (Build.VERSION.SDK_INT >= 28) loadCatalog();
        if (groups.isEmpty()) {
            actor.setEnabled(false);
            actor.setAnimVisible(false);
            controls.setVisibility(View.GONE);
            browser.setVisibility(View.GONE);
            caption.setText(Build.VERSION.SDK_INT < 28 ? "本机系统暂不支持动态预览" : "未找到本地动作，请检查安装包");
            return;
        }
        if (pack.hasSound && sound.available()) {
            SharedPreferences prefs = V5Placement.prefs(c);
            soundToggle.setText("音效");
            soundToggle.setTextColor(GREEN);
            soundToggle.setTextSize(14);
            soundToggle.setSwitchPadding(dp(c, 4));
            soundToggle.setMinHeight(dp(c, 48));
            pad(soundToggle, 6, 0);
            soundToggle.setChecked(prefs.getBoolean("dragon-preview-sound", false));
            soundToggle.setOnCheckedChangeListener((view, enabled) -> {
                prefs.edit().putBoolean("dragon-preview-sound", enabled).apply();
                if (enabled) play(index, playing);
                else sound.stop();
            });
            soundToggle.setVisibility(View.VISIBLE);
        }
        grid.setAdapter(tiles);
        highlightGroup();
    }

    private LinearLayout column() {
        LinearLayout box = new LinearLayout(c);
        box.setOrientation(LinearLayout.VERTICAL);
        return box;
    }

    private Button control(LinearLayout parent, String name, boolean primary, Runnable action) {
        Button b = button(c, name, primary ? GREEN : WHITE, primary ? WHITE : GREEN, false);
        b.setOnClickListener(v -> action.run());
        LinearLayout.LayoutParams size = new LinearLayout.LayoutParams(0, WRAP_CONTENT, 1);
        size.setMargins(dp(c, 4), 0, dp(c, 4), 0);
        parent.addView(b, size);
        return b;
    }

    private void loadCatalog() {
        AssetManager assets = c.getAssets();
        Map<String,List<Clip>> categories = new LinkedHashMap<>();
        List<Clip> all = new ArrayList<>(), demo = new ArrayList<>();
        try (BufferedReader in = new BufferedReader(new InputStreamReader(
                assets.open(pack.catalog()), StandardCharsets.UTF_8))) {
            String[] names = assets.list(pack.folder);
            if (names == null) return;
            Set<String> files = new HashSet<>(Arrays.asList(names));
            for (Clip clip : pack == MotionPack.FISH ? FISH_SCENES : SCENES) if (files.contains(clip.id + ".webp")) demo.add(clip);
            String row;
            while ((row = in.readLine()) != null) {
                String[] fields = row.split("\t");
                if (fields.length != 3 || !files.remove(fields[0] + ".webp")) continue;
                PetState state = fields[0].startsWith("talk_") ? PetState.SPEAKING : PetState.IDLE;
                Clip clip = new Clip(fields[0], fields[1], state);
                all.add(clip);
                categories.computeIfAbsent(fields[2], key -> new ArrayList<>()).add(clip);
            }
        } catch (IOException ignored) { return; }
        if (all.isEmpty()) return;
        if (!demo.isEmpty()) addGroup("场景演示", demo);
        addGroup("全部 " + all.size(), all);
        categories.forEach(this::addGroup);
    }

    private void addGroup(String title, List<Clip> clips) {
        int position = groups.size();
        groups.add(clips);
        Button b = button(c, title, 0, GREEN, false);
        pad(b, 12, 4);
        b.setOnClickListener(v -> {
            group = position;
            highlightGroup();
            play(0, false);
        });
        tabs.addView(b);
    }

    private void highlightGroup() {
        for (int i = 0; i < tabs.getChildCount(); i++) {
            Button b = (Button) tabs.getChildAt(i);
            b.setSelected(i == group);
            b.setBackground(surface(c, i == group ? GREEN : 0, 14, false));
            b.setTextColor(i == group ? WHITE : GREEN);
            if (i == group) strip.smoothScrollTo(b.getLeft() - (strip.getWidth() - b.getWidth()) / 2, 0);
        }
        grid.setSelection(0);
    }

    private void interrupt() {
        int target = groups.get(0).indexOf(INTERRUPT);
        if (target < 0) { stop(); return; }
        group = 0;
        highlightGroup();
        play(target, false);
    }

    private void play(int position, boolean continuous) {
        if (closed || !focused) return;
        int ticket = ++generation;
        actor.removeCallbacks(advance);
        sound.stop();
        boolean animated = ValueAnimator.areAnimatorsEnabled();
        soundToggle.setEnabled(animated);
        playing = continuous && animated;
        autoplay.setEnabled(animated);
        autoplay.setAlpha(animated ? 1f : .55f);
        autoplay.setText(playing ? "停止" : "连播");
        index = position;
        Clip clip = tiles.getItem(position);
        caption.setText(clip.label + (animated ? "    " + (index + 1) + " / " + tiles.getCount() : " · 系统动画已关闭"));
        actor.setContentDescription(clip.state == PetState.SPEAKING ? "轻点打断讲解" : "重播" + clip.label);
        tiles.notifyDataSetChanged();
        if (position < grid.getFirstVisiblePosition() || position > grid.getLastVisiblePosition()) grid.setSelection(position);
        long started = SystemClock.uptimeMillis();
        actor.setAnimVisible(true);
        actor.playBundled(clip.id, clip.state, false, () -> {
            if (pack.hasSound && ticket == generation && soundToggle.isChecked()) sound.play(clip.id);
        }, () -> {
            if (ticket != generation) return;
            sound.stop();
            if (playing) {
                actor.postDelayed(advance, Math.max(100, started + 1200 - SystemClock.uptimeMillis()));
            }
        });
    }

    private void stop() {
        ++generation;
        playing = false;
        sound.stop();
        actor.removeCallbacks(advance);
        autoplay.setText("连播");
        actor.setAnimVisible(false);
    }

    @Override protected void onStart() {
        super.onStart();
        host.addOnAttachStateChangeListener(this);
    }
    @Override public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        focused = hasFocus;
        if (closed || groups.isEmpty()) return;
        if (focused) play(index, false);
        else stop();
    }
    @Override public void onViewAttachedToWindow(View v) {}
    @Override public void onViewDetachedFromWindow(View v) { dismiss(); }
    @Override protected void onStop() {
        closed = true;
        host.removeOnAttachStateChangeListener(this);
        stop();
        actor.destroy();
        super.onStop();
    }

    private final class Tiles extends BaseAdapter {
        @Override public int getCount() { return groups.get(group).size(); }
        @Override public Clip getItem(int i) { return groups.get(group).get(i); }
        @Override public long getItemId(int i) { return i; }
        @Override public View getView(int position, View recycled, ViewGroup parent) {
            TextView cell = recycled == null ? text(c, "", 14, GREEN, true) : (TextView) recycled;
            cell.setText(getItem(position).label);
            cell.setGravity(Gravity.CENTER);
            cell.setMinHeight(dp(c, 48));
            android.graphics.drawable.GradientDrawable tile = surface(c, position == index ? MINT : WHITE, 12, false);
            if (position == index) tile.setStroke(dp(c, 1), GREEN);
            cell.setBackground(tile);
            cell.setSelected(position == index);
            pad(cell, 3, 6);
            return cell;
        }
    }
}
