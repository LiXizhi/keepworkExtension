package com.keepwork.mobile;

import android.app.Activity;
import android.content.Context;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.view.Gravity;
import android.widget.*;
import java.util.function.Consumer;

/** Offline companion selection. The posters are stills from the original character sets. */
final class CompanionPicker extends LinearLayout {
    enum Role {
        CLAUDE("claude","圣女果","Claude","语言与出版",0xFFF9EBE3,R.drawable.portrait_claude),
        GPT("gpt","小龙女","GPT","教学与创客",0xFFE4EFEB,R.drawable.portrait_gpt),
        GEMINI("gemini","哈基米","Gemini","视觉与空间设计",0xFFF2EAF7,R.drawable.portrait_gemini),
        GROK("grok","大小姐","Grok","天文与科普",0xFFE7EBF8,R.drawable.portrait_grok),
        QWEN("qwen","千金金","Qwen","商品与运营",0xFFF5ECDD,R.drawable.portrait_qwen),
        KIMI("kimi","小狐狸","Kimi","档案与馆藏研究",0xFFF8EAE0,R.drawable.portrait_kimi),
        GLM("glm","嘎拉吗","GLM","知识与信息结构",0xFFE7EEEC,R.drawable.portrait_glm),
        MINIMAX("minimax","小田螺","MiniMax","音乐与舞台",0xFFF5E5ED,R.drawable.portrait_minimax),
        DEEPSEEK("deepseek","大肥鱼","DeepSeek","数学与工程",0xFFDFEEF3,R.drawable.portrait_deepseek);

        final String id, name, model, focus;
        final int tint, portrait;
        Role(String id,String name,String model,String focus,int tint,int portrait) {
            this.id=id; this.name=name; this.model=model; this.focus=focus;
            this.tint=tint; this.portrait=portrait;
        }
        static Role find(String id) {
            for (Role role : values()) if (role.id.equals(id)) return role;
            return null;
        }
    }
    static final int PAPER=0xFFF8F7F2, INK=0xFF192E29, GREEN=0xFF204C42,
            EDGE=0xFFD1DAD5, MUTED=0xFF50655F, WHITE=0xFFFFFFFF;
    static int dp(Context c,float value) {
        return Math.round(c.getResources().getDisplayMetrics().density*value);
    }
    static GradientDrawable shape(Context c,int fill,int radius,int stroke,int width) {
        GradientDrawable bg=new GradientDrawable();
        bg.setColor(fill); bg.setCornerRadius(dp(c,radius));
        if (width>0) bg.setStroke(dp(c,width),stroke);
        return bg;
    }
    static TextView text(Context c,String title,int size,int color,boolean bold) {
        TextView view=new TextView(c); view.setText(title); view.setTextSize(size);
        view.setTextColor(color); if(bold) view.setTypeface(Typeface.DEFAULT,Typeface.BOLD);
        return view;
    }
    private final LinearLayout[] cards=new LinearLayout[Role.values().length];
    private final TextView[] checks=new TextView[cards.length];
    private final Button confirm;
    private Role selection;

    CompanionPicker(Activity owner,String initial,Consumer<String> onConfirm) {
        super(owner); setOrientation(VERTICAL); setBackgroundColor(PAPER);
        selection=Role.find(initial);
        ScrollView scroll=new ScrollView(owner); scroll.setFillViewport(true);
        addView(scroll,new LayoutParams(-1,0,1));
        LinearLayout list=new LinearLayout(owner); list.setOrientation(VERTICAL);
        list.setPadding(dp(owner,16),dp(owner,20),dp(owner,16),dp(owner,8));
        scroll.addView(list);
        list.addView(text(owner,"选择你的 AI 陪伴角色",28,INK,true));
        TextView help=text(owner,"选一位伙伴，在工作时陪伴你。之后可以更换。",14,MUTED,false);
        help.setPadding(0,dp(owner,4),0,dp(owner,14)); list.addView(help);
        int width=getResources().getConfiguration().screenWidthDp;
        float scale=getResources().getConfiguration().fontScale;
        int columns=width>=360 && scale<=1.15f ? 3 : (width>=300 && scale<=1.65f ? 2 : 1);
        LinearLayout row=null;
        for (Role role: Role.values()) {
            int i=role.ordinal();
            if(i%columns==0) { row=new LinearLayout(owner); row.setBaselineAligned(false); list.addView(row); }
            LinearLayout tile=new LinearLayout(owner); cards[i]=tile;
            tile.setOrientation(VERTICAL); tile.setGravity(Gravity.TOP|Gravity.CENTER_HORIZONTAL);
            tile.setPadding(dp(owner,4),dp(owner,5),dp(owner,4),dp(owner,8));
            LayoutParams cell=new LayoutParams(0,-1,1); cell.setMargins(dp(owner,3),dp(owner,3),dp(owner,3),dp(owner,3));
            row.addView(tile,cell); tile.setFocusable(true);
            FrameLayout art=new FrameLayout(owner); tile.addView(art,new LayoutParams(-1,dp(owner,69)));
            ImageView portrait=new ImageView(owner); portrait.setImageResource(role.portrait);
            portrait.setScaleType(ImageView.ScaleType.FIT_CENTER);
            art.addView(portrait,new FrameLayout.LayoutParams(-1,-1));
            TextView check=text(owner,"✓",12,WHITE,true); checks[i]=check;
            check.setGravity(Gravity.CENTER); check.setBackground(shape(owner,GREEN,20,0,0));
            art.addView(check,new FrameLayout.LayoutParams(dp(owner,22),dp(owner,22),Gravity.TOP|Gravity.END));
            TextView name=text(owner,role.name,16,INK,true); name.setGravity(Gravity.CENTER);
            tile.addView(name);
            TextView model=text(owner,role.model,13,GREEN,true); model.setGravity(Gravity.CENTER);
            tile.addView(model);
            TextView focus=text(owner,role.focus,12,MUTED,false); focus.setGravity(Gravity.CENTER);
            tile.addView(focus); tile.setOnClickListener(v->{selection=role; refresh();});
            if (i==cards.length-1 && (i+1)%columns!=0) {
                for(int j=(i+1)%columns;j<columns;j++)row.addView(new Space(owner),cell);
            }
        }
        LinearLayout footer=new LinearLayout(owner); footer.setPadding(dp(owner,20),dp(owner,8),dp(owner,20),dp(owner,12));
        addView(footer); confirm=new Button(owner); confirm.setAllCaps(false); confirm.setTextSize(16);
        confirm.setMinHeight(dp(owner,48)); confirm.setTextColor(WHITE);
        footer.addView(confirm,new LayoutParams(-1,-2));
        confirm.setOnClickListener(v->{if(selection!=null)onConfirm.accept(selection.id);});
        refresh();
    }
    private void refresh() {
        for(Role role:Role.values()) {
            boolean selected=role==selection;
            LinearLayout tile=cards[role.ordinal()]; tile.setSelected(selected);
            tile.setBackground(shape(getContext(),role.tint,16,selected?GREEN:EDGE,selected?2:1));
            tile.setContentDescription(role.name+"，"+role.model+"，"+role.focus+(selected?"，已选中":""));
            checks[role.ordinal()].setVisibility(selected?VISIBLE:INVISIBLE);
        }
        confirm.setEnabled(selection!=null);
        confirm.setBackground(shape(getContext(),selection==null?0xFF647670:GREEN,14,0,0));
        confirm.setText(selection==null?"请选择一位伙伴":"与"+selection.name+"一起工作");
    }
}
