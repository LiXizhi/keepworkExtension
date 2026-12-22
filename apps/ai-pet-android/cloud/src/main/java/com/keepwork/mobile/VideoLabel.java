package com.keepwork.mobile;

import java.util.Arrays;
import java.util.function.Consumer;

/** Strict one-line reader for the inside of an already located English button.
 * Every glyph must stand on its own against the full alphabet. An unknown
 * character, touching letters, or a second line defers to the normal reader. */
final class VideoLabel {
    private VideoLabel() {}

    interface Fonts {
        // 64 x 64, opaque white on black, sans regular / bold / black.
        void draw(char letter, int style, int[] argb);
    }

    private static final String[] WORDS = {
            "OK", "GO", "LIVE", "PLAY", "STOP", "NEXT", "HOME", "MENU", "BACK", "SKIP",
            "AUTO", "MUTE", "LOOP", "START", "PAUSE", "REPLAY", "RETRY"
    };
    private static final String LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ!0123456789";
    static int vocabularySize() { return WORDS.length; }
    static int readout(String speech) {
        for (int i = 0; i < WORDS.length; i++)
            if (("标志是" + WORDS[i] + "。").equals(speech)) return i;
        return -1;
    }
    private static final int COLS = 12, ROWS = 16;
    // Only normalized synthetic type specimens outlive a read.
    private static Glyph[][] templates;

    static void warm(Fonts fonts) { templates(fonts); }

    static String spokenWord(String word) {
        for (String known : WORDS) if (known.equalsIgnoreCase(word)) return known;
        return word;
    }

    static String read(int[] source, int stride, int x, int y, int w, int h, Fonts fonts) {
        return read(source,stride,x,y,w,h,fonts,null);
    }

    // First pass only. A later pass may still recognize the label.
    enum Miss { MASK, BOUNDS, TEMPLATE, SPACING, SHAPE, AMBIGUOUS, VOCABULARY }

    private static String miss(Consumer<Miss> diagnostic, Miss reason) {
        if (diagnostic != null) diagnostic.accept(reason);
        return "";
    }

    static String read(int[] source, int stride, int x, int y, int w, int h, Fonts fonts, Consumer<Miss> diagnostic) {
        if (source == null || stride <= 0 || source.length % stride != 0 || fonts == null
                || w < 18 || h < 16 || w > 768 || h > 384 || x < 0 || x > stride - w
                || y < 0 || y > source.length / stride - h) return "";
        byte[] mask = new byte[w*h], work = new byte[w*h];
        try {
            // A rim connected to the outside is not ink. Reject a row whose
            // edge runs into a glyph rather than truncating a character.
            if (!extract(source,stride,x,y,w,h,mask,164,86)) return miss(diagnostic,Miss.MASK);
            String result = match(mask,w,h,fonts,diagnostic);
            if (!result.isEmpty()) return result;
            // Narrow antialiased joins and undo the common lean of oblique
            // capitals before segmenting again. All passes still have to
            // identify every glyph, including any final punctuation.
            String slanted = deskew(mask,work,w,h,fonts);
            if (!extract(source,stride,x,y,w,h,mask,194,61)) return slanted;
            String narrow = match(mask,w,h,fonts,null);
            if (narrow.isEmpty()) narrow = deskew(mask,work,w,h,fonts);
            if (!slanted.isEmpty() && !narrow.isEmpty() && !slanted.equals(narrow)) return "";
            return slanted.isEmpty() ? narrow : slanted;
        } catch (RuntimeException unavailable) {
            return "";
        } finally {
            Arrays.fill(mask,(byte)0);
            Arrays.fill(work,(byte)0);
        }
    }

    private static boolean extract(int[] source, int stride, int x, int y, int w, int h,
                                   byte[] mask, int high, int low) {
        int white = 0, black = 0;
        Arrays.fill(mask,(byte)0);
        for (int j = 0; j < h; j++) {
            for (int i = 0; i < w; i++) {
                int p = source[(y+j)*stride+x+i];
                if ((p >>> 24) != 255) return false;
                int r = p>>16 & 255, g = p>>8 & 255, b = p & 255;
                if (Math.min(r,Math.min(g,b)) >= high) mask[j*w+i] = 1;
                else if (Math.max(r,Math.max(g,b)) <= low) mask[j*w+i] = -1;
            }
            int left = j*w, right = left+w-1;
            byte a = mask[left], b = mask[right];
            while (a != 0 && left <= right && mask[left] == a) mask[left++] = 0;
            while (b != 0 && right >= left && mask[right] == b) mask[right--] = 0;
            if (Math.abs(2*j+1-h) < .5*h && (left-j*w > w*.2 || (j+1)*w-1-right > w*.2))
                return false;
            for (int i = left; i <= right; i++) {
                double dx = (2*(i%w) + 1.0)/w - 1, dy = (2*j + 1.0)/h - 1;
                if (Math.abs(dx) > .94 || Math.abs(dy) > .78
                        || (Math.abs(w-h) <= h*.12 && dx*dx + dy*dy > .88)) mask[i] = 0;
                if (mask[i] > 0) white++;
                if (mask[i] < 0) black++;
            }
        }
        if (Math.max(white,black) < w*h*.018) return false;
        int ink = white > black ? 1 : -1;
        if (Math.min(white,black) > 0) {
            // Allow a thin, contrasting shadow only if it follows the
            // foreground. An independent symbol invalidates the whole read.
            if (Math.min(white,black) > Math.max(white,black)*.85) return false;
            for (int i = 0; i < mask.length; i++)
                if (mask[i] == -ink && !near(mask,i,w,h,ink)) return false;
        }
        for (int i = 0; i < mask.length; i++) mask[i] = (byte)(mask[i] == ink ? 1 : 0);
        return true;
    }

    private static boolean near(byte[] mask, int at, int w, int h, int ink) {
        for (int y = Math.max(0,at/w-2); y <= Math.min(h-1,at/w+2); y++)
            for (int x = Math.max(0,at%w-2); x <= Math.min(w-1,at%w+2); x++)
                if (mask[y*w+x] == ink) return true;
        return false;
    }

    private static String deskew(byte[] mask, byte[] work, int w, int h, Fonts fonts) {
        Arrays.fill(work,(byte)0);
        for (int i = 0; i < mask.length; i++) if (mask[i] != 0) {
            int shift = Math.round((2*(i/w)+1-h)*.11f);
            if (i%w+shift < 0 || i%w+shift >= w) return "";
            work[i+shift] = 1;
        }
        return match(work,w,h,fonts,null);
    }

    private static String match(byte[] ink, int w, int h, Fonts fonts, Consumer<Miss> diagnostic) {
        int l = w, r = -1, t = h, b = -1;
        for (int i = 0; i < ink.length; i++) if (ink[i] != 0) {
            l = Math.min(l,i%w); r = Math.max(r,i%w);
            t = Math.min(t,i/w); b = Math.max(b,i/w);
        }
        int height = b-t+1;
        if (height < 9 || height > h*.69 || height < h*.16 || r-l+1 < height
                || l < w*.05 || r >= w*.95 || Math.abs(t+b+1-h) > h*.18
                || Math.abs(l+r+1-w) > w*.18) return miss(diagnostic,Miss.BOUNDS);
        int options = (1 << WORDS.length)-1;
        int count = 0, start = l;
        double error = 0;
        Glyph[][] bank = templates(fonts);
        if (bank == null) return miss(diagnostic,Miss.TEMPLATE);
        while (start <= r) {
            int end = start;
            while (end <= r && occupied(ink,w,end,t,b)) {
                // Kerning may leave no empty column even though adjacent
                // letters never meet along a horizontal or diagonal pixel.
                if (end > start && !joined(ink,w,end,t,b)) break;
                end++;
            }
            if (end-start < 2 || end-start > height*1.25 || count > 6) return miss(diagnostic,Miss.SPACING);
            Glyph letter = new Glyph(ink,w,start,end,t,b);
            try {
                if (letter.height < height*.82) return miss(diagnostic,Miss.SHAPE);
                double best = 1, next = 1;
                char selected = 0;
                for (int i = 0; i < bank.length; i++) {
                    double distance = 1;
                    for (Glyph reference : bank[i]) distance = Math.min(distance,reference.distance(letter));
                    if (distance < best) {
                        next = best;
                        best = distance;
                        selected = LETTERS.charAt(i);
                    } else next = Math.min(next,distance);
                }
                // A compressed glyph with a poor absolute fit needs more
                // separation, particularly with digit lookalikes such as 5/S.
                if (best > .17) return miss(diagnostic,Miss.SHAPE);
                if (selected >= '0' && selected <= '9'
                        || next-best < (best > .115 ? .065 : .04)) return miss(diagnostic,Miss.AMBIGUOUS);
                if (selected == 'S' && letter.coverage[1] >= 12 && letter.coverage[2] >= 12)
                    return miss(diagnostic,Miss.AMBIGUOUS); // square top-left corner of a five
                if (selected == '!') {
                    if (end <= r || !letter.hasGap) return miss(diagnostic,Miss.SHAPE);
                } else {
                    if (letter.hasGap) return miss(diagnostic,Miss.SHAPE);
                    // Narrow the vocabulary; never assemble arbitrary input text.
                    for (int i = 0; i < WORDS.length; i++)
                        if (count >= WORDS[i].length() || WORDS[i].charAt(count) != selected)
                            options &= ~(1<<i);
                    if (options == 0) return miss(diagnostic,Miss.VOCABULARY);
                    count++;
                    error += best;
                }
            } finally {
                Arrays.fill(letter.coverage,0);
            }
            start = end;
            while (start <= r && !occupied(ink,w,start,t,b)) start++;
            if (start-end > height*.48) return miss(diagnostic,Miss.SPACING);
        }
        if (error > count*.125) return miss(diagnostic,Miss.SHAPE);
        for (int i = 0; i < WORDS.length; i++)
            if ((options & (1<<i)) != 0 && WORDS[i].length() == count) return WORDS[i];
        return miss(diagnostic,Miss.VOCABULARY);
    }

    private static boolean joined(byte[] ink, int w, int x, int t, int b) {
        for (int i=t*w+x; i<=b*w+x; i+=w) {
            if (ink[i] == 0) continue;
            if (ink[i-1] != 0 || (i/w > t && ink[i-w-1] != 0) || (i/w < b && ink[i+w-1] != 0)) return true;
        }
        return false;
    }

    private static boolean occupied(byte[] ink, int width, int x, int top, int bottom) {
        for (int j = top; j <= bottom; j++) if (ink[j*width+x] != 0) return true;
        return false;
    }

    private static synchronized Glyph[][] templates(Fonts fonts) {
        if (templates != null) return templates;
        Glyph[][] bank = new Glyph[LETTERS.length()][3];
        int[] pixels = new int[64*64];
        byte[] ink = new byte[pixels.length];
        for (int i = 0; i < bank.length; i++) for (int style = 0; style < 3; style++) {
            Arrays.fill(pixels,0);
            fonts.draw(LETTERS.charAt(i),style,pixels);
            int left = 64, right = -1;
            for (int p = 0; p < pixels.length; p++) {
                ink[p] = (byte)((pixels[p] & 255) >= 128 ? 1 : 0);
                if (ink[p] != 0) { left = Math.min(left,p%64); right = Math.max(right,p%64); }
            }
            if (left <= 0 || right >= 63 || right < left) return null;
            Glyph glyph = new Glyph(ink,64,left,right+1,0,63);
            if (glyph.height < 20) return null;
            bank[i][style] = glyph;
        }
        return templates = bank;
    }

    private static final class Glyph {
        final int height;
        final double ratio;
        final int[] coverage = new int[COLS*ROWS];
        boolean hasGap;

        Glyph(byte[] ink, int stride, int x, int end, int t, int b) {
            int top = b+1, bottom = t-1;
            for (int y = t; y <= b; y++) {
                int i = x;
                while (i < end && ink[y*stride+i] == 0) i++;
                if (i == end) continue;
                if (top <= b && y > bottom+1) hasGap = true;
                top = Math.min(top,y);
                bottom = y;
            }
            height = bottom-top+1;
            ratio = (double)(end-x)/height;
            // Average a 4 x 4 grid in each cell to reduce sensitivity to pixel alignment.
            for (int j = 0; j < 4*ROWS; j++) {
                int row = top + (2*j+1)*height/(8*ROWS);
                for (int i = 0; i < 4*COLS; i++) {
                    int col = x + (2*i+1)*(end-x)/(8*COLS);
                    coverage[j/4*COLS+i/4] += ink[row*stride+col];
                }
            }
        }

        // Symmetric foreground disagreement, plus a penalty for stretched strokes.
        double distance(Glyph other) {
            double stretch = Math.abs(Math.log(ratio / other.ratio));
            if (stretch > .32) return 1;
            int difference = 0, total = 0;
            for (int i = 0; i < coverage.length; i++) {
                difference += Math.abs(coverage[i]-other.coverage[i]);
                total += coverage[i]+other.coverage[i];
            }
            return (double)difference / Math.max(total,1) + .20*stretch;
        }
    }
}
