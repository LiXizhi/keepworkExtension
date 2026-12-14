package com.keepwork.mobile;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.text.InputType;
import android.view.Gravity;
import android.graphics.Typeface;
import static com.keepwork.mobile.PhoneUi.*;
import android.widget.*;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

final class WorkspacePane extends LinearLayout {
    static { System.loadLibrary("keepwork_mobile"); }
    static native byte[] rpc(String root, byte[] request);
    private final Activity activity;
    private final WorkingPet pet;
    private final File root;
    private final EditText name, editor;
    private final Button overlayBtn, files, save, create, copy;
    private final TextView status;
    private final Runnable overlayStateSync = this::syncOverlayButton;
    private final ExecutorService worker = Executors.newSingleThreadExecutor();
    private String saved = "", opened = "";
    private int nextId;

    WorkspacePane(Activity owner, Runnable showChat, WorkingPet pet,
                  Runnable toggleOverlay, Runnable remoteSettings, Runnable settings,
                  Runnable openRealtimeVoice, Runnable interaction) {
        super(owner);
        activity = owner; this.pet=pet;
        root = new File(owner.getFilesDir(), "workspace");
        setOrientation(VERTICAL);
        ScrollView scroll = new ScrollView(owner);
        scroll.setFillViewport(true);
        scroll.setClipToPadding(false);
        scroll.setVerticalScrollBarEnabled(false);
        addView(scroll, new LayoutParams(-1, -1));
        LinearLayout sheet = new LinearLayout(owner);
        sheet.setOrientation(VERTICAL);
        pad(sheet, 16, 12);
        sheet.setFocusableInTouchMode(true);
        scroll.addView(sheet);

        TextView title = text(owner, "工作区", 25, INK, true);
        if (android.os.Build.VERSION.SDK_INT >= 28) title.setAccessibilityHeading(true);
        LinearLayout heading = new LinearLayout(owner);
        heading.setGravity(Gravity.CENTER_VERTICAL);
        sheet.addView(heading);
        heading.addView(title, new LayoutParams(0, -2, 1));
        overlayBtn = PhoneUi.button(owner, "悬浮宠", MINT, GREEN, false);
        overlayBtn.setOnClickListener(v -> toggleOverlay.run());
        heading.addView(overlayBtn);
        syncOverlayButton();
        PetOverlayService.addRunningListener(overlayStateSync);
        Button remoteBtn = PhoneUi.button(owner, "远程电脑", WHITE, GREEN, true);
        remoteBtn.setOnClickListener(v -> remoteSettings.run());
        LayoutParams btnGap = new LayoutParams(-2, -2);
        btnGap.setMarginStart(dp(owner, 6));
        heading.addView(remoteBtn, btnGap);
        Button preferences = PhoneUi.button(owner, "设置", WHITE, GREEN, false);
        preferences.setOnClickListener(v -> settings.run());
        heading.addView(preferences, btnGap);
        Button realtimeVoiceBtn = PhoneUi.button(owner, "开启豆包实时语音（后台/锁屏持续监听）", 0xFF0E7490, WHITE, false);
        realtimeVoiceBtn.setOnClickListener(v -> openRealtimeVoice.run());
        sheet.addView(realtimeVoiceBtn, spaced(10));
        LinearLayout bar = new LinearLayout(owner);
        sheet.addView(bar, spaced(10));
        files = button(bar, "打开", this::list);
        create = button(bar, "新建", () -> discardOr(() -> replace("", "")));
        save = button(bar, "保存", this::saveFile);

        LinearLayout document = new LinearLayout(owner);
        document.setOrientation(VERTICAL);
        document.setBackground(surface(owner, WHITE, 16, true));
        pad(document, 14, 10);
        LayoutParams documentSize = new LayoutParams(-1, -2, 1);
        documentSize.topMargin = dp(owner, 12);
        sheet.addView(document, documentSize);
        TextView fileLabel = text(owner, "文件名", 12, MUTED, true);
        document.addView(fileLabel);
        name = new EditText(owner);
        name.setId(android.view.View.generateViewId());
        fileLabel.setLabelFor(name.getId());
        name.setSingleLine();
        name.setHint("例如 notes.md");
        name.setTextSize(17);
        name.setTextColor(INK);
        name.setHintTextColor(MUTED);
        name.setBackgroundColor(WHITE);
        name.setMinHeight(dp(owner, 48));
        pad(name, 0, 4);
        document.addView(name);

        android.view.View line = new android.view.View(owner);
        line.setBackgroundColor(LINE);
        document.addView(line, new LayoutParams(-1, dp(owner, 1)));
        editor = new EditText(owner);
        editor.setGravity(Gravity.TOP | Gravity.START);
        editor.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        editor.setTypeface(Typeface.DEFAULT);
        editor.setTextColor(INK);
        editor.setHintTextColor(MUTED);
        editor.setTextSize(16);
        editor.setLineSpacing(dp(owner, 3), 1);
        editor.setHint("在这里输入文件内容…");
        editor.setBackgroundColor(WHITE);
        editor.setMinLines(4);
        pad(editor, 0, 12);
        document.addView(editor, new LayoutParams(-1, -2, 1));

        status = text(owner, "", 13, MUTED, false);
        status.setAccessibilityLiveRegion(ACCESSIBILITY_LIVE_REGION_POLITE);
        status.setVisibility(GONE);
        sheet.addView(status, spaced(8));
        copy = PhoneUi.button(owner, "复制内容并打开聊天", MINT, GREEN, false);
        sheet.addView(copy, spaced(10));
        copy.setOnClickListener(v -> {
            ClipboardManager clipboard = (ClipboardManager)owner.getSystemService(Context.CLIPBOARD_SERVICE);
            clipboard.setPrimaryClip(ClipData.newPlainText(name.getText(), editor.getText().toString()));
            showChat.run();
        });
        android.text.TextWatcher editing = new android.text.TextWatcher() {
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            public void onTextChanged(CharSequence s, int start, int before, int count) { interaction.run(); }
            public void afterTextChanged(android.text.Editable s) {}
        };
        name.addTextChangedListener(editing);
        editor.addTextChangedListener(editing);
        setFocusableInTouchMode(true); requestFocus();
    }

    private LayoutParams spaced(int top) {
        LayoutParams lp = new LayoutParams(-1, -2);
        lp.topMargin = dp(activity, top);
        return lp;
    }
    private Button button(LinearLayout row, String label, Runnable click) {
        boolean primary = label.equals("保存");
        Button b = PhoneUi.button(activity, label, primary ? GREEN : WHITE, primary ? WHITE : GREEN, !primary);
        LayoutParams lp = new LayoutParams(0, -2, 1);
        if (row.getChildCount() > 0) lp.setMarginStart(dp(activity, 8));
        row.addView(b, lp);
        b.setOnClickListener(v -> click.run());
        return b;
    }
    private void feedback(String message) {
        status.setText(message);
        status.setVisibility(message.isEmpty() ? GONE : VISIBLE);
    }
    private void replace(String path,String text) {
        opened = path; saved = text; name.setText(path); editor.setText(text);
        feedback(path.isEmpty() ? "" : "已打开 " + path);
    }
    private void discardOr(Runnable next) {
        if (editor.getText().toString().equals(saved) && name.getText().toString().equals(opened)) { next.run(); return; }
        new AlertDialog.Builder(activity).setMessage("放弃尚未保存的更改？")
            .setPositiveButton("放弃更改", (d,w)->next.run()).setNegativeButton("取消",null).show();
    }
    private interface After { void accept(String result) throws Exception; }
    private JSONObject args(String path, String content) {
        JSONObject args = new JSONObject();
        try { if(path!=null) args.put("path",path); if(content!=null) args.put("content",content); }
        catch(org.json.JSONException e) { throw new IllegalStateException(e); }
        return args;
    }
    private void setBusy(boolean busy) {
        for (android.view.View v : new android.view.View[]{name,editor,files,save,create,copy}) v.setEnabled(!busy);
    }
    private void call(String tool, JSONObject args, After done) {
        call(tool,args,done,null);
    }
    private void call(String tool, JSONObject args, After done, Runnable fallback) {
        int id=++nextId; setBusy(true);
        worker.execute(() -> {
            try {
                if (!root.isDirectory() && !root.mkdirs()) throw new IOException("工作区暂时无法打开");
                JSONObject req=new JSONObject().put("jsonrpc","2.0").put("id",id).put("method","tools/call")
                    .put("params",new JSONObject().put("name",tool).put("arguments",args));
                byte[] data=rpc(root.getAbsolutePath(),req.toString().getBytes(StandardCharsets.UTF_8));
                if(data==null) throw new IOException("Rust 工作区无响应");
                JSONObject reply=new JSONObject(new String(data,StandardCharsets.UTF_8));
                if(reply.has("error")) throw new IOException(reply.getJSONObject("error").optString("message"));
                JSONObject result=reply.getJSONObject("result");
                String text=result.getJSONArray("content").getJSONObject(0).getString("text");
                if(result.optBoolean("isError")) throw new IOException(text);
                activity.runOnUiThread(() -> { if(activity.isDestroyed()) return; setBusy(false);
                    if(pet!=null)pet.tool(tool);
                    try {done.accept(text);} catch(Exception e){feedback("操作失败 · "+e.getMessage());} });
            } catch(Exception e) {
                activity.runOnUiThread(() -> {if(activity.isDestroyed()) return; setBusy(false);if(fallback!=null) fallback.run();else feedback("操作失败 · "+e.getMessage());});
            }
        });
    }
    private String[] names(String text) throws Exception {
        JSONArray array=new JSONArray(text); String[] names=new String[array.length()];
        for(int i=0;i<array.length();i++) names[i]=array.getString(i);
        return names;
    }
    private void list() {
        call("workspace_list",args(null,null), text -> choose("",names(text)));
    }
    private void choose(String directory,String[] entries) {
        AlertDialog.Builder picker=new AlertDialog.Builder(activity)
            .setTitle(directory.isEmpty()?"工作区文件":directory)
            .setNegativeButton("取消",null);
        if(entries.length==0) picker.setMessage("此目录还没有文件");
        else picker.setItems(entries,(dialog,index)->{
            String path=directory.isEmpty()?entries[index]:directory+"/"+entries[index];
            if(path.endsWith("/")){
                String folder=path.substring(0,path.length()-1);
                call("workspace_list",args(folder,null),text->choose(folder,names(text)));
            } else {
                discardOr(()->call("read_file",args(path,null),content->replace(path,content)));
            }
        });
        if(!directory.isEmpty()) picker.setNeutralButton("工作区根目录",(d,w)->list());
        picker.show();
    }
    private void saveFile() {
        String path=name.getText().toString();
        if(path.trim().isEmpty()){name.setError("请输入文件名");return;}
        String value=editor.getText().toString();
        Runnable write=()->call("write_file",args(path,value), result->{opened=path;saved=value;feedback("已保存 "+path);});
        if(path.equals(opened)){write.run();return;}
        int slash=path.lastIndexOf('/');
        String directory=slash<0?"":path.substring(0,slash);
        String leaf=path.substring(slash+1);
        call("workspace_list",args(directory,null),text->{
            if(java.util.Arrays.asList(names(text)).contains(leaf))
                new AlertDialog.Builder(activity).setMessage("覆盖已有文件 "+path+"？")
                    .setPositiveButton("覆盖",(d,w)->write.run()).setNegativeButton("取消",null).show();
            else write.run();
        },write);
    }
    void syncOverlayButton() {
        boolean active = PetOverlayService.isRunning();
        overlayBtn.setText(active ? "关闭浮层" : "悬浮宠");
        overlayBtn.setTextColor(active ? WHITE : GREEN);
        overlayBtn.setBackground(new android.graphics.drawable.RippleDrawable(
                android.content.res.ColorStateList.valueOf(0x22245548),
                surface(activity, active ? GREEN : MINT, 12, false),
                null));
    }

    void close() {
        PetOverlayService.removeRunningListener(overlayStateSync);
        worker.shutdown();
    }
}
