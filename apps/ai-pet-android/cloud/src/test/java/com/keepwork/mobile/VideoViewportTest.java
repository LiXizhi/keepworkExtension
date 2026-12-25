package com.keepwork.mobile;

import java.util.Arrays;

/** Synthetic packed ARGB only. Bounds are full-width with an exclusive bottom. */
public final class VideoViewportTest {
    private static final int BLACK = 0xff000000, WHITE = -1;

    private static void rect(int[] p, int w, int x, int y, int width, int height, int c) {
        for (int r=y;r<y+height;r++) Arrays.fill(p,r*w+x,r*w+x+width,c);
    }

    private static int[] scene(int w, int h, int top, int bottom) {
        int[] p = new int[w*h];
        Arrays.fill(p, BLACK);
        for (int y=top;y<bottom;y++) {
            for (int x=0;x<w;x++) {
                int r = 32 + (x*143/w);
                int g = 48 + 120*(y-top)/(bottom-top);
                p[y*w+x] = 0xff000000 | r<<16 | g<<8 | 170;
            }
        }
        return p;
    }

    private static void expect(int[] p, int w, int h, int top, int bottom) {
        int[] original = p.clone();
        VideoViewport v = VideoViewport.inspect(p,w,h);
        if (v == null || v.top != top || v.bottom != bottom || !Arrays.equals(original,p))
            throw new AssertionError("Lost or changed pixels " + w + "x" + h);
    }

    private static void reject(int[] p, int w, int h) {
        if (VideoViewport.inspect(p,w,h) != null) throw new AssertionError("Ambiguous candidate");
    }

    private static void player(int w, int h, int top, int bottom) {
        int[] p = scene(w,h,top,bottom);
        expect(p,w,h,top,bottom);
        // A solid dark pill with a white label, beneath an otherwise clear frame.
        int x = w/3, y = bottom + w/24;
        rect(p,w,x,y,w/3,w/19,0xff282828);
        for (int i=0;i<7;i++) rect(p,w,x+w/20+i*w/32,y+w/60,w/70,w/50,WHITE);
        rect(p,w,w-w/14,top-w/7,w/24,w/24,WHITE);
        rect(p,w,w/18,h-w/11,w/22,w/23,0xffbcbcbc);
        rect(p,w,w*8/9,h-w/10,w/19,w/20,WHITE);
        expect(p,w,h,top,bottom);

        int[] q = p.clone();
        rect(q,w,w/3,top-2,w/3,2,WHITE);
        reject(q,w,h); // subtitle clipped at the edge
        q = p.clone();
        rect(q,w,w/3,bottom+1,1,1,WHITE);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,0,top/3,w,w/6,0xffcd2431);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,w/3,h-w/4,w/3,w/7,0xff497b88);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,0,(top+bottom)/2,w,1,BLACK);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,w/2,top,1,bottom-top,BLACK);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,w/2,top,2,bottom-top,0xff444444);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,0,(top+bottom)/2,w,2,0xffc0c0c0);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,0,top,w/2,bottom-top,0xffd33211);
        reject(q,w,h); // abrupt full-height division, no black gap
        q = p.clone();
        rect(q,w,0,top,w,bottom-top,0xff0d100e);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,0,top,w,bottom-top,0xff999999);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,0,top,w,bottom-top,0xff28679a);
        reject(q,w,h); // flat panel
        q = p.clone();
        rect(q,w,0,top,w/3,bottom-top,BLACK);
        reject(q,w,h);
        q = p.clone();
        rect(q,w,0,top,w/3,3,BLACK);
        reject(q,w,h); // edges don't line up
        q = p.clone();
        rect(q,w,0,0,w,top,0xff030303);
        reject(q,w,h);
        p[0] = 0;
        reject(p,w,h);

        q = scene(w,h,top,bottom);
        for (int i=0;i<9;i++) rect(q,w,x+i*w/32,y,w/64,w/24,WHITE);
        reject(q,w,h); // disconnected lettering is not a control
        q = scene(w,h,top,bottom);
        rect(q,w,x,y,w/3,w/19,0xff222344);
        reject(q,w,h); // colored strip
        q = scene(w,h,top,bottom);
        rect(q,w,x,y,w/3,w/19,0xff222222);
        reject(q,w,h); // undecorated floating panel

        q = scene(w,h,top,bottom);
        rect(q,w,0,top-1,w,1,0xff0a1419);
        rect(q,w,0,bottom,w,1,0xff0a1419);
        expect(q,w,h,top-1,bottom+1); // keep one antialias row on either edge
        rect(q,w,0,top-2,w,1,0xff0a1419);
        reject(q,w,h); // no general tolerance for shadows
    }

    public static void main(String[] args) {
        // Only second-pass local compression of a large whole frame.
        if (VideoViewport.compactEdge(640,18*1024) != 0
                || VideoViewport.compactEdge(448,36*1024) != 0
                || VideoViewport.compactEdge(640,36*1024) != 448
                || VideoViewport.compactEdge(640,25*1024) != 512
                || VideoViewport.compactEdge(640,19*1024) != 544)
            throw new AssertionError("scene JPEG budget");
        player(1080,2460,793,1400);
        player(562,1280,413,729);
        player(360,820,288,558);
        player(216,492,165,327);
        reject(null,400,900);
        reject(new int[10],100,200);
        reject(new int[10],Integer.MAX_VALUE,Integer.MAX_VALUE);
        reject(scene(640,360,0,360),640,360);
        reject(scene(360,820,0,820),360,820);
        reject(scene(360,820,80,350),360,820);
        reject(scene(360,820,358,462),360,820);
        System.out.println("PASS portrait player viewport, controls, split screens, captions, ambiguity");
    }
}
