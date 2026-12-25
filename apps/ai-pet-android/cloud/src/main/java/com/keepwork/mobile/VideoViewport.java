package com.keepwork.mobile;

/**
 * A full-width landscape clip inside a portrait player, for whole-scene
 * questions only. Never maps button, label or subject coordinates. An
 * ambiguous player returns null so the caller can keep the original view.
 */
final class VideoViewport {
    // Budget the actual encoded bytes, not just the source dimensions.
    // JPEG size roughly tracks area. Avoid trading away all small objects
    // on busy frames and do not resample an already compact video.
    static int compactEdge(int edge, int encodedBytes) {
        final int budget = 18 * 1024;
        if (encodedBytes <= budget || edge <= 448) return 0;
        int estimate = (int) (edge * Math.sqrt((double) budget / encodedBytes));
        return Math.max(448, Math.min(544, estimate / 32 * 32));
    }

    private static final int BLACK = 0xff000000;
    final int top, bottom; // [top, bottom) in the original packed ARGB frame

    private VideoViewport(int top, int bottom) {
        this.top = top;
        this.bottom = bottom;
    }

    static VideoViewport inspect(int[] pixels, int w, int h) {
        if (pixels == null || w < 160 || 2L*h < 3L*w || h > 3L*w
                || (long)w*h != pixels.length) return null;

        // The first and last strong edges must span the same width.
        // Do not choose the better of two possible pictures.
        int top = -1, bottom = -1;
        for (int y=0;y<h;y++) {
            if (!wide(pixels,y*w,w)) continue;
            if (top < 0) top = y;
            bottom = y+1;
        }
        int height = bottom-top;
        if (top < h/6 || h-bottom < h/6 || height < w/2 || height > w*5/6
                || Math.abs(top+bottom-h) > w/3
                || !wide(pixels,(top+1)*w,w) || !wide(pixels,(bottom-2)*w,w)) return null;
        if (!picture(pixels,w,top,bottom)) return null;
        // A downsampled edge may blend into one dark but still full-width
        // scanline. Preserve it, and require pure black immediately beyond.
        if (fringe(pixels,(top-1)*w,w)) top--;
        if (fringe(pixels,bottom*w,w)) bottom++;
        if (!bar(pixels,w,top-1,-1,top)
                || !bar(pixels,w,bottom,1,h-bottom)) return null;
        return new VideoViewport(top,bottom);
    }

    private static boolean wide(int[] p, int start, int w) {
        int lit=0, left=0, right=0;
        for (int x=0;x<w;x++) {
            if ((p[start+x] & 0x00e0e0e0) == 0) continue;
            lit++;
            if (x < w/6) left++;
            if (x >= w-w/6) right++;
        }
        return lit >= w*3/4 && left >= w/12 && right >= w/12;
    }

    private static boolean fringe(int[] p, int start, int w) {
        for (int x=0;x<w;x++) {
            int c=p[start+x];
            if (c==BLACK || (c>>>24)!=255 || (c&0x00e0e0e0)!=0) return false;
        }
        return true;
    }

    private static boolean jump(int c, int n) {
        return Math.abs(((c>>>16)&255)-((n>>>16)&255)) >= 88
                || Math.abs(((c>>>8)&255)-((n>>>8)&255)) >= 88
                || Math.abs((c&255)-(n&255)) >= 88;
    }

    private static boolean picture(int[] p, int w, int top, int bottom) {
        int height=bottom-top, colored=0, bright=0, changes=0;
        int[] light = new int[w], gray = new int[w], seams = new int[w];
        for (int y=top;y<bottom;y++) {
            int lit=0, neutral=0, jumps=0;
            for (int x=0;x<w;x++) {
                int c=p[y*w+x];
                if ((c>>>24) != 255) return false;
                int r=(c>>>16)&255, g=(c>>>8)&255, b=c&255;
                int high=Math.max(r,Math.max(g,b)), low=Math.min(r,Math.min(g,b));
                if (high >= 32) { lit++; light[x]++; }
                if (high-low <= 6) { neutral++; gray[x]++; }
                if (x > 0 && jump(c,p[y*w+x-1])) seams[x]++;
                if (y > top && jump(c,p[(y-1)*w+x])) jumps++;
                if (high >= 80 && high-low >= 28) colored++;
                // A single solid panel is not evidence of a scene.
                if (x >= w/8 && (c&0x00e0e0e0) != (p[y*w+x-w/8]&0x00e0e0e0)) changes++;
            }
            if (lit < w/3 || neutral >= w*19/20 || jumps >= w*9/10) return false;
            bright += lit;
        }
        // A horizontal or vertical separator may indicate multiple windows.
        for (int x=w/8;x<w-w/8;x++)
            if (light[x] < height/6 || gray[x] >= height*19/20 || seams[x] >= height*9/10) return false;
        long area=(long)w*height;
        return bright >= area*2/3 && colored >= area/12 && changes >= area/12;
    }

    // Require large continuous stretches of pure black above and below.
    // Permit sparse neutral player chrome near the outside and one dark
    // capsule just below the clip. No centering assumption can erase text
    // crossing the edge or turn a band of subtitles into a second image.
    private static boolean bar(int[] p, int w, int start, int step, int depth) {
        int longest=0, run=0, edgeInk=0, left=w, right=-1, first=-1, last=-1;
        for (int d=0;d<depth;d++) {
            int ink=0, outer=0;
            for (int x=0;x<w;x++) {
                int c=p[(start+step*d)*w+x];
                if (c==BLACK) continue;
                if ((c>>>24) != 255) return false;
                int r=(c>>>16)&255, g=(c>>>8)&255, b=c&255;
                boolean gray = Math.max(r,Math.max(g,b))-Math.min(r,Math.min(g,b)) <= 8;
                if (d >= w/32 && (x < w/8 || x >= w-w/8 || depth-d <= w/5)) {
                    if (!gray) return false;
                    outer++;
                    continue;
                }
                if (step < 0 || d < w/48 || d >= w/5) return false;
                if (first < 0) first=d;
                last=d;
                left = Math.min(left,x);
                right = Math.max(right,x);
                ink++;
            }
            if (outer > w/3) return false;
            edgeInk += outer;
            run = ink==0 && outer==0 ? run+1 : 0;
            longest = Math.max(longest,run);
        }
        if (longest < w/6 || edgeInk > (long)w*w/24) return false;
        if (first < 0) return true;
        int width=right-left+1, height=last-first+1;
        if (width < w/5 || width > w/2 || height < w/36 || height > w/10
                || Math.abs(left+right-w) > w/5) return false;
        // The body must be a filled dark control, not individual letters.
        int neutral=0, marks=0;
        for (int y=start+first;y<=start+last;y++) {
            int filled=0;
            for (int x=left;x<=right;x++) {
                int c=p[y*w+x];
                if (c==BLACK) continue;
                filled++;
                int r=(c>>>16)&255, g=(c>>>8)&255, b=c&255;
                int high=Math.max(r,Math.max(g,b));
                if (high-Math.min(r,Math.min(g,b)) > 8) return false;
                if (high >= 12 && high <= 96) neutral++;
                if (high >= 160) marks++;
            }
            if (filled < width/2) return false;
        }
        return marks > (long)width*height/100 && neutral >= (long)width*height/2;
    }
}
