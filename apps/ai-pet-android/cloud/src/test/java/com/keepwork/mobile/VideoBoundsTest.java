package com.keepwork.mobile;

import java.util.Arrays;

/** Synthetic packed pixels only. No Android graphics, projection or fixture files. */
public final class VideoBoundsTest {
    private static final int BLACK = 0xff000000, SCENE = 0xff416288;

    private static int[] frame(int w, int h, int left, int top, int right, int bottom) {
        int[] pixels = new int[w * h];
        Arrays.fill(pixels, BLACK);
        for (int row = top; row < h - bottom; row++)
            Arrays.fill(pixels, row * w + left, (row + 1) * w - right, SCENE);
        return pixels;
    }

    private static void expect(int[] pixels, int w, int h, int x, int y) {
        int[] before = pixels.clone();
        VideoBounds b = VideoBounds.inspect(pixels, w, h);
        if (b.x != x || b.y != y || b.width != w - 2*x || b.height != h - 2*y)
            throw new AssertionError("Unexpected crop for " + w + "x" + h + ": " + b.x + "," + b.y);
        if (!Arrays.equals(before, pixels)) throw new AssertionError("Input modified");
        for (int i = 0; i < w*h; i++) {
            int px = i % w, py = i / w;
            if ((px < x || px >= w-x || py < y || py >= h-y) && pixels[i] != BLACK)
                throw new AssertionError("Content outside crop");
        }
    }

    private static void playerControls() {
        int w = 400, h = 900;
        int[] p = frame(w,h,0,188,0,180);
        for (int row=12; row<38; row++) p[row*w+w-10] = 0xffffffff;
        for (int row=862; row<865; row++) Arrays.fill(p,row*w+20,row*w+w-20,0xffdddddd);
        for (int j=850; j<858; j++) Arrays.fill(p,j*w+32,j*w+45,0xffeeeeee);
        int[] before = p.clone();
        VideoBounds b = VideoBounds.figure(p,w,h);
        if (b.y!=180 || b.height!=540 || !Arrays.equals(p,before))
            throw new AssertionError("Portrait video with player controls");
        expect(p,w,h,0,0);
        VideoBounds raw = VideoBounds.inspect(p,w,h);
        VideoBounds upperScene = raw.sceneWindow(b,-1), lowerScene = raw.sceneWindow(b,1);
        if (upperScene.y!=180 || upperScene.height!=324 || lowerScene.y!=396 || lowerScene.height!=324
                || lowerScene.width!=w || upperScene.width!=w || raw.sceneWindow(raw,1)!=raw
                || raw.sceneWindow(b,0)!=raw || raw.sceneWindow(b,-2)!=raw)
            throw new AssertionError("Only crop an explicit single region of a verified player");
        VideoBounds top = raw.window(-1), bottom = raw.window(1);
        VideoBounds high = top.forDrawing(b,-1), low = bottom.forDrawing(b,1);
        if (!high.coversBand(upperScene) || !low.coversBand(lowerScene)
                || high.coversBand(lowerScene) || low.coversBand(upperScene)
                || upperScene.coversBand(high) || lowerScene.coversBand(low)
                || !lowerScene.coversBand(lowerScene) || low.coversBand(raw))
            throw new AssertionError("The entire measured region must fit the permitted band");
        if (high.y != 180 || high.y+high.height != top.y+top.height || high.width != w
                || low.y != bottom.y || low.y+low.height != 720 || low.width != w)
            throw new AssertionError("Retain middle overlap and trim only verified outer controls");
        if (bottom.forDrawing(b,0) != bottom || bottom.forDrawing(b,2) != bottom
                || bottom.forDrawing(b,-1) != bottom || bottom.forDrawing(raw,1) != bottom
                || low.forDrawing(b,1) != low || raw.forDrawing(b,1) != raw
                || bottom.forDrawing(VideoBounds.figure(frame(w,h,0,380,0,380),w,h),1) != bottom)
            throw new AssertionError("Unchanged for invalid, already trimmed or too narrow windows");
        VideoBounds wrongWidth = VideoBounds.figure(frame(w-2,h,0,180,0,180),w-2,h);
        if (raw.sceneWindow(wrongWidth,1)!=raw || bottom.sceneWindow(b,-1)!=bottom
                || raw.sceneWindow(VideoBounds.figure(frame(w,h,0,380,0,380),w,h),1)!=raw)
            throw new AssertionError("Ambiguous or clipped scene");
        VideoBounds clipped = bottom.window(1);
        if (bottom.forDrawing(wrongWidth,1) != bottom || clipped.forDrawing(b,1) != clipped)
            throw new AssertionError("Never lose part of the detected subject");
        int[] dark = p.clone();
        for (int y=862; y<865; y++) Arrays.fill(dark,y*w+20,y*w+w-20,0xff373737);
        if (VideoBounds.figure(dark,w,h).y!=0) throw new AssertionError("Unlit stripe");
        for (int knob : new int[]{72, 198, 310}) {
            int[] track = p.clone();
            // A light played part, a dim remaining track and subpixel edges.
            for (int row=861; row<866; row++) {
                boolean fringe = row==861 || row==865;
                Arrays.fill(track,row*w+20,row*w+knob,fringe?0xff404040:0xffeeeeee);
                Arrays.fill(track,row*w+knob,row*w+380,fringe?0xff171717:0xff303030);
            }
            for (int dy=-5; dy<=5; dy++) {
                int half=(int)Math.sqrt(32-dy*dy);
                Arrays.fill(track,(863+dy)*w+knob-half,(863+dy)*w+knob+half+1,0xffffffff);
            }
            if (VideoBounds.figure(track,w,h).y!=180) throw new AssertionError("Seek thumb");
            int[] square = track.clone();
            for (int dy=-5; dy<=5; dy++)
                Arrays.fill(square,(863+dy)*w+knob-6,(863+dy)*w+knob+7,0xffffffff);
            if (VideoBounds.figure(square,w,h).y!=0) throw new AssertionError("Square over track");
            track[867*w+knob] = BLACK;
            if (VideoBounds.figure(track,w,h).y!=0) throw new AssertionError("Split thumb");
            track[867*w+knob] = 0xffffffff;
            Arrays.fill(track,867*w+knob+40,867*w+knob+45,0xffffffff);
            if (VideoBounds.figure(track,w,h).y!=0) throw new AssertionError("Separate mark");
        }
        int[] block = p.clone();
        for (int y=816; y<846; y++) Arrays.fill(block,y*w+145,y*w+225,0xff101010);
        if (VideoBounds.figure(block,w,h).y!=0) throw new AssertionError("Dark panel above track");
        if (bottom.forDrawing(VideoBounds.figure(block,w,h),1) != bottom)
            throw new AssertionError("Ambiguous player may contain a subject");
        for (int x : new int[]{200, 370}) {
            int[] person = p.clone();
            for (int y=-13; y<=13; y++) for (int i=-13; i<=13; i++)
                if (i*i+y*y<=169 && (Math.abs(i)-4)*(Math.abs(i)-4)+(y+4)*(y+4)>4)
                    person[(827+y)*w+x+i] = 0xffeeeeee;
            for (int y=844; y<859; y++) Arrays.fill(person,y*w+x-4,y*w+x+5,0xffeeeeee);
            if (VideoBounds.figure(person,w,h).y!=0) throw new AssertionError("Figure near controls");
        }
        for (int color : new int[]{0x00000000, 0xffffffff, 0xff000001, SCENE}) {
            int[] noise = p.clone();
            noise[110*w+27] = color;
            if (VideoBounds.figure(noise,w,h).y!=0) throw new AssertionError("Gap interrupted");
        }
        p[13*w+w-10] = SCENE;
        if (VideoBounds.figure(p,w,h).y!=0) throw new AssertionError("Colored toolbar");
        p[13*w+w-10] = 0xffffffff;
        Arrays.fill(p,862*w,865*w,BLACK);
        if (VideoBounds.figure(p,w,h).y!=0) throw new AssertionError("No track");
        int[] oneSide = frame(w,h,0,120,0,180);
        if (VideoBounds.figure(oneSide,w,h).y!=0) throw new AssertionError("Lopsided");
    }

    public static void main(String[] args) {
        playerControls();
        for (int tint : new int[]{0xff030710,0xff0c0c0c}) {
            int[] dim = frame(320,720,0,146,0,146);
            Arrays.fill(dim,146*320,574*320,tint);
            if (VideoBounds.figure(dim,320,720).y != 146) throw new AssertionError("Dim player");
            expect(dim,320,720,0,0);
            dim[144*320+17] = dim[575*320+17] = 0xffffffff;
            if (VideoBounds.figure(dim,320,720).y != 0) throw new AssertionError("Isolated marks");
        }
        VideoBounds active = VideoBounds.inspect(frame(640,400,0,20,0,20),640,400);
        VideoBounds upper = active.window(-1), lower = active.window(1);
        if (upper.width != 640 || upper.y != 20 || upper.height != 216 || lower.y != 164
                || lower.height != 216 || lower.width != 640 || active.window(0) != active)
            throw new AssertionError("Window band outside visible video");
        expect(frame(576,1280,0,478,0,478),576,1280,0,478);
        expect(frame(1280,576,478,0,478,0),1280,576,478,0);
        expect(frame(103,135,14,20,15,21),103,135,14,20);
        expect(frame(103,135,15,21,14,20),103,135,14,20);
        expect(frame(128,128,16,20,16,20),128,128,16,20);
        expect(frame(128,128,0,0,0,0),128,128,0,0);
        expect(frame(128,128,0,16,0,20),128,128,0,0);
        expect(frame(128,128,22,0,0,0),128,128,0,0);
        expect(frame(128,128,2,0,2,0),128,128,0,0);
        expect(frame(128,128,48,48,48,48),128,128,0,0);
        expect(frame(128,128,0,56,0,56),128,128,0,0);
        expect(frame(129,129,0,65,0,64),129,129,0,0);
        expect(new int[128*128],128,128,0,0);
        for (int pixel : new int[]{0xff000001,0xff010000,0xff000100,0x00000000,0xffffffff}) {
            int[] vertical = frame(128,128,0,32,0,32);
            vertical[17*128+127] = pixel;
            expect(vertical,128,128,0,0);
            int[] horizontal = frame(128,128,32,0,32,0);
            horizontal[127*128+110] = pixel;
            expect(horizontal,128,128,0,0);
        }
        // Even a symmetric interruption by sparse text must not be taken for a clean edge.
        int[] text = frame(128,128,0,32,0,32);
        text[20*128+55] = text[107*128+55] = 0xffffffff;
        expect(text,128,128,0,0);
        int[] fade = frame(128,128,0,32,0,32);
        Arrays.fill(fade,32*128,33*128,0xff090908);
        expect(fade,128,128,0,0);
        int[] thin = frame(128,128,32,0,32,0);
        for (int y = 0; y < 128; y++) thin[y*128+33] = BLACK;
        expect(thin,128,128,0,0);
        expect(new int[128*128+4],128,128,0,0);
        expect(new int[0],0,0,0,0);
        if (VideoBounds.inspect(null,128,128).width != 128
                || VideoBounds.inspect(new int[0],65536,65536).width != 65536)
            throw new AssertionError("Invalid packed dimensions");
        System.out.println("PASS synthetic video margins, preserved pixels and uncertain boundaries");
    }
}
