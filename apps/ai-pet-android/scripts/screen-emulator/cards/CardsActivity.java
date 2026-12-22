package com.baifan.lab.cards;

import android.app.Activity;
import android.content.Intent;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.os.Bundle;
import android.view.View;
import android.view.WindowManager;

/** No network or storage. The same activity redraws different shapes and seven-segment numbers. */
public class CardsActivity extends Activity {
    private static final int[] COLORS = {0xffe02626, 0xff245fff, 0xff16a349, 0xff9e2be3};
    private static final String[] NUMBERS = {"472", "835", "619", "253"};
    private static final int[] SEGMENTS = {63, 6, 91, 79, 102, 109, 125, 7, 127, 111};
    private int page;
    private View sheet;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        sheet = new View(this) {
            @Override protected void onDraw(Canvas c) {
                c.drawColor(Color.WHITE);
                c.translate(getWidth() / 2f, getHeight() / 2f);
                float unit = Math.min(getWidth(), getHeight()) / 1000f;
                c.scale(unit, unit);
                Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
                p.setColor(COLORS[page]);
                if (page == 0) {
                    c.drawCircle(0, -165, 260, p);
                } else if (page == 2) {
                    c.drawRect(-260, -425, 260, 95, p);
                } else {
                    Path shape = new Path();
                    shape.moveTo(0, -425);
                    int side = page == 1 ? 95 : -165;
                    shape.lineTo(260, side);
                    shape.lineTo(0, 95);
                    shape.lineTo(-260, side);
                    shape.close();
                    c.drawPath(shape, p);
                }
                p.setColor(Color.BLACK);
                for (int col = 0; col < 3; col++) {
                    int bits = SEGMENTS[NUMBERS[page].charAt(col) - '0'];
                    int cx = (col - 1) * 195;
                    for (int bit = 0; bit < 7; bit++) {
                        if ((bits & (1 << bit)) == 0) continue;
                        int x = cx + new int[]{0,70,70,0,-70,-70,0}[bit];
                        int y = 175 + new int[]{0,62,186,248,186,62,124}[bit];
                        boolean horizontal = bit == 0 || bit == 3 || bit == 6;
                        int w = horizontal ? 60 : 14;
                        int h = horizontal ? 14 : 50;
                        c.drawRect(x - w, y - h, x + w, y + h, p);
                    }
                }
            }
        };
        setContentView(sheet);
        onNewIntent(getIntent());
    }

    @Override public void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        String choice = intent.getStringExtra("card");
        page = choice != null && choice.length() == 1 ? Math.max(0, "ABCD".indexOf(choice)) : 0;
        sheet.invalidate();
    }
}
