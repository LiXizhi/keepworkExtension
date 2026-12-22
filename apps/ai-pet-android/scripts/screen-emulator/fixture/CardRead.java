package com.keepwork.mobile;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import java.io.IOException;
import java.util.Arrays;
import java.util.function.BooleanSupplier;

/** Read only the four synthetic cards from the captured JPEG. No access to card activity state. */
final class CardRead {
    private static int color(int pixel) {
        int r = (pixel >> 16) & 255, g = (pixel >> 8) & 255, b = pixel & 255;
        if (r > 155 && g < 100 && b < 110) return 0;
        if (b > 160 && r < 85 && g < 145) return 1;
        if (g > 100 && b < 145 && r < 85 && g > r + 50) return 2;
        if (r > 95 && b > 145 && g < 105) return 3;
        return 4;
    }

    static String read(byte[] jpeg, BooleanSupplier keep) throws IOException {
        Bitmap bitmap = BitmapFactory.decodeByteArray(jpeg, 0, jpeg.length);
        if (bitmap == null) throw new IOException();
        int w = bitmap.getWidth(), h = bitmap.getHeight();
        int[] pixels = new int[w * h];
        try {
            bitmap.getPixels(pixels, 0, w, 0, 0, w, h);
            int[] count = new int[5];
            for (int pixel : pixels) count[color(pixel)]++;
            int ink = 0;
            for (int i = 1; i < 4; i++) if (count[i] > count[ink]) ink = i;
            if (count[ink] < 1000 || !keep.getAsBoolean()) throw new IOException();
            int left = w, right = 0, top = h, bottom = 0;
            for (int y = 0; y < h; y++) {
                for (int x = 0; x < w; x++) {
                    if (color(pixels[y * w + x]) != ink) continue;
                    left = Math.min(left, x);
                    right = Math.max(right, x);
                    top = Math.min(top, y);
                    bottom = Math.max(bottom, y);
                }
            }
            float unit = (right - left + 1) / 520f;
            int center = (left + right) / 2;
            int area = (right - left + 1) * (bottom - top + 1);
            float fill = (float) count[ink] / area;
            int lower = Math.round(top + .8f * (bottom - top));
            boolean wideBase = color(pixels[lower * w + center + Math.round(165 * unit)]) == ink;
            String shape = fill > .92f ? "正方形" : fill > .68f ? "圆形" : wideBase ? "三角形" : "菱形";
            String[] colors = {"红色", "蓝色", "绿色", "紫色"};
            int[] offsetsX = {0,70,70,0,-70,-70,0};
            int[] offsetsY = {0,62,186,248,186,62,124};
            int[] numbers = {63,6,91,79,102,109,125,7,127,111};
            StringBuilder digits = new StringBuilder();
            for (int col = -1; col <= 1; col++) {
                int bits = 0;
                for (int bit = 0; bit < 7; bit++) {
                    int x = center + Math.round((col * 195 + offsetsX[bit]) * unit);
                    int y = bottom + Math.round((80 + offsetsY[bit]) * unit);
                    if (x < 0 || x >= w || y < 0 || y >= h) throw new IOException();
                    if ((pixels[y * w + x] & 255) < 90) bits |= 1 << bit;
                }
                for (int i = 0; i < numbers.length; i++) if (numbers[i] == bits) digits.append(i);
            }
            if (digits.length() != 3 || !keep.getAsBoolean()) throw new IOException();
            return colors[ink] + shape + "，" + digits + "。";
        } finally {
            Arrays.fill(pixels, 0);
            Arrays.fill(jpeg, (byte) 0);
            bitmap.recycle();
        }
    }
}
