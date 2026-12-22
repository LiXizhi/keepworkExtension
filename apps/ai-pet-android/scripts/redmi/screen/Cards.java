package com.baifan.cardcheck102;
import android.app.Activity;
import android.graphics.*;
import android.view.*;
import android.content.Intent;
public class Cards extends Activity {
    int index;
    boolean prepareOnly;
    private void configure(Intent i) {
        prepareOnly = i.getBooleanExtra("prepareOnly", false);
        android.content.SharedPreferences prefs = getSharedPreferences("card", MODE_PRIVATE);
        index = Math.max(0, Math.min(2, i.getIntExtra("page", prefs.getInt("start", 0))));
        // The launcher can recreate this task in another process. Only the
        // public starting page number needs to survive the initial handoff.
        if (prepareOnly) prefs.edit().putInt("start", index).apply();
    }
    @Override public void onCreate(android.os.Bundle b){super.onCreate(b); configure(getIntent());
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        setContentView(new View(this) {
            { setOnClickListener(v->{index=(index+1)%3; invalidate();}); }
            protected void onDraw(Canvas c){
                c.drawColor(Color.WHITE);
                c.save(); c.translate(getWidth()/2f,getHeight()/2f); c.scale(getWidth()/1000f,getWidth()/1000f);
                Paint p=new Paint(1);p.setColor(new int[]{0xffe21618,0xff144eff,0xff00b42f}[index]);
                if(index==0)c.drawCircle(0,-192,280,p);
                if(index==1){Path path=new Path();path.moveTo(0,-509);path.lineTo(320,65);path.lineTo(-320,65);path.close();c.drawPath(path,p);}
                if(index==2)c.drawRect(-270,-465,270,75,p);
                p.setColor(Color.BLACK);p.setTextSize(275);p.setTextAlign(Paint.Align.CENTER);p.setFakeBoldText(true);
                c.drawText(new String[]{"583","926","741"}[index],0,430,p);c.restore();
                setContentDescription("TestPage"+index);
            }
        });
    }
    @Override public void onNewIntent(Intent i){super.onNewIntent(i);
        if(i.hasExtra("page")){configure(i);getWindow().getDecorView().requestLayout();}
    }
    @Override protected void onStop(){
        super.onStop();
        // Remove only the initial unshared task. Android can now list the
        // launcher once, without a second tile for this task under Recents.
        if (prepareOnly && isTaskRoot()) finishAndRemoveTask();
    }
}
