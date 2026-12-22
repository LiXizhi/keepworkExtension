package com.keepwork.mobile;

import java.util.Arrays;
import java.util.ArrayList;

/** Sparse line art only. Describe the angle in the image, never infer facing or movement. */
final class VideoPose {
    enum Miss { EDGE, EDGE_STRIP, EDGE_PATCH, TOP, BOTTOM, MULTIPLE, MULTIPLE_CENTER,
        MULTIPLE_LOW, MULTIPLE_BODY, CROWD, FAINT, HEAD, BODY,
        MULTIPLE_LOW_NONE, MULTIPLE_LOW_ONE,
        // Ordered by progress through a single candidate's body search.
        BODY_FILL, BODY_FOOT, BODY_LEG, BODY_HIP, BODY_LENGTH, BODY_TORSO,
        BODY_ANGLE, BODY_CONFLICT, BODY_LIMIT }
    private static final String[] PHRASES = {
            "站着", "上身接近水平", "上身向画面左侧倾斜", "上身向画面右侧倾斜"
    };
    static int size() { return PHRASES.length; }
    static int indexOf(String phrase) {
        for (int i = 0; i < PHRASES.length; i++) if (PHRASES[i].equals(phrase)) return i;
        return -1;
    }
    private final int w, h;
    private final byte[] mask;
    private int sceneSide;
    private boolean prominent = true;
    private static final byte INK = -1, LIGHT = 1, VISITED = 2;
    private static final double[] COS = new double[24], SIN = new double[24];
    static {
        for (int i = 0; i < COS.length; i++) {
            double angle = i * Math.PI / 12;
            COS[i] = Math.cos(angle);
            SIN[i] = Math.sin(angle);
        }
    }

    private VideoPose(int width, int height) {
        w = width;
        h = height;
        mask = new byte[w*h];
    }

    static String read(int[] argb, int stride, int x, int y, int width, int height) {
        return read(argb, stride, x, y, width, height, null);
    }

    static String read(int[] argb, int stride, int x, int y, int width, int height,
                       java.util.function.Consumer<Miss> diagnostic) {
        return read(argb, stride, x, y, width, height, diagnostic, null);
    }

    // The optional phrase is a single-frame hypothesis for independent
    // verification. A rejected frame still returns the empty string.
    static String read(int[] argb, int stride, int x, int y, int width, int height,
                       java.util.function.Consumer<Miss> diagnostic,
                       java.util.function.Consumer<String> candidate) {
        return read(argb,stride,x,y,width,height,diagnostic,candidate,null);
    }

    static String read(int[] argb, int stride, int x, int y, int width, int height,
                       java.util.function.Consumer<Miss> diagnostic,
                       java.util.function.Consumer<String> candidate,
                       java.util.function.Consumer<Guard> rejected) {
        return read(argb,stride,x,y,width,height,diagnostic,candidate,rejected,null);
    }

    // A veto is never a candidate. It can only suppress an incompatible
    // remote answer about the same frame, not supply missing information.
    static String read(int[] argb, int stride, int x, int y, int width, int height,
                       java.util.function.Consumer<Miss> diagnostic,
                       java.util.function.Consumer<String> candidate,
                       java.util.function.Consumer<Guard> rejected,
                       java.util.function.Consumer<String> veto) {
        return analyze(argb,stride,x,y,width,height,diagnostic,candidate,rejected,veto,0);
    }

    // Only the requested half of a verified player. Never infer a scene
    // from a partial skeleton, the remote-verification candidate or the pose name.
    static boolean hasSubject(int[] argb, int stride, int x, int y, int width, int height, int side) {
        return (side == 1 || side == -1)
                && !analyze(argb,stride,x,y,width,height,null,null,null,null,side).isEmpty();
    }

    private static String analyze(int[] argb, int stride, int x, int y, int width, int height,
                                  java.util.function.Consumer<Miss> diagnostic,
                                  java.util.function.Consumer<String> candidate,
                                  java.util.function.Consumer<Guard> rejected,
                                  java.util.function.Consumer<String> veto, int sceneSide) {
        if (argb == null || stride <= 0 || argb.length % stride != 0 || width < 96 || height < 96
                || x < 0 || y < 0 || x > stride - width || y > argb.length / stride - height
                || width > 4096 || height > 4096 || width * height > 2000000) return "";
        VideoPose detector = new VideoPose(width,height);
        if (diagnostic != null) detector.bodyStage = Miss.BODY_FILL;
        int[] neutral = new int[60];
        try {
            int dim = 0, count = 0, highlights = 0;
            for (int j = 0; j < height; j++) {
                int offset = (j+y)*stride+x;
                for (int i = 0; i < width; i++) {
                    int c = argb[offset+i];
                    if ((c >>> 24) != 255) return "";
                    int r = (c >>> 16)&255, g = (c >>> 8)&255, b = c&255;
                    int min = Math.min(r,Math.min(g,b)), max = Math.max(r,Math.max(g,b));
                    if (max <= 58) detector.mask[j*width+i] = INK;
                    else if (min >= 106 && max - min <= 35) {
                        detector.mask[j*width+i] = LIGHT;
                        highlights++;
                    }
                    if (max <= 60) dim++;
                    if (min >= 20 && max < neutral.length && max-min <= 5) {
                        neutral[g]++;
                        count++;
                    }
                }
            }
            // A dark overlay can reduce even the lightest strokes to ink.
            // Estimate a neutral highlight below the normal black threshold,
            // ignoring sparse bright controls. Keep those controls and any
            // brighter second person in the same connected-component pass.
            int n = width*height;
            if (dim >= .82*n && count >= .002*n && count <= .19*n) {
                int peak = neutral.length-1, tail = count/9;
                while (peak >= 24 && (tail -= neutral[peak]) > 0) peak--;
                if (peak >= 24) {
                    // Increasing contrast can fill in a brighter face's eyes
                    // or rim. Do not lose a second subject at the original
                    // exposure, even if its body is outside the band.
                    if (highlights >= 16) {
                        String bright = detector.find(argb,stride,y*stride+x,null);
                        if (!bright.isEmpty() || detector.miss != Miss.HEAD) {
                            if (diagnostic != null) diagnostic.accept(bright.isEmpty() ? detector.miss : Miss.MULTIPLE);
                            return "";
                        }
                    }
                    detector.remap(argb,stride,y*stride+x,peak);
                }
            }
            if (candidate != null || veto != null || sceneSide != 0) detector.bodyStage = Miss.BODY_FILL;
            detector.sceneSide = sceneSide;
            detector.guard = null;
            detector.veto = veto;
            String pose = detector.find(argb, stride, y*stride+x, candidate);
            if (sceneSide != 0 && (!detector.prominent || detector.guard != null)) return "";
            if (rejected != null && detector.miss == Miss.MULTIPLE_LOW_ONE && detector.guard != null)
                rejected.accept(detector.guard);
            if (pose.isEmpty() && diagnostic != null) diagnostic.accept(detector.miss);
            return pose;
        } finally {
            Arrays.fill(neutral,0);
            Arrays.fill(detector.mask,(byte)0);
        }
    }

    // Scale the thresholds instead of producing another image. No change
    // to the frame used by the caller or by the single remote fallback.
    private void remap(int[] pixels, int stride, int offset, int peak) {
        int dark = (59*peak-1)/202, bright = (106*peak+201)/202;
        int white = (255*peak+201)/202, spread = (35*peak+101)/202;
        for (int j=0; j<h; j++,offset+=stride) for (int i=0; i<w; i++) {
            int c = pixels[offset+i], r = (c>>>16)&255, g = (c>>>8)&255, b = c&255;
            int lo = Math.min(r,Math.min(g,b)), hi = Math.max(r,Math.max(g,b));
            mask[j*w+i] = hi <= dark ? INK : lo >= bright && Math.min(hi,white)-lo <= spread ? LIGHT : 0;
        }
    }

    private byte at(int x, int y) {
        if (x < 0 || y < 0 || x >= w || y >= h) return 0;
        byte value = mask[y*w+x];
        return value == VISITED ? LIGHT : value;
    }

    // A thin seek bar near the bottom may run right to the edge. Its
    // triangular play button can look like a small face on a dark overlay.
    // Require a straight, long track, a thumb and controls beneath it.
    private int controlsTop() {
        for (int y = 4*h/5; y < h - 12; y++) {
            int x = 0;
            while (x < w) {
                if (at(x,y) != LIGHT) { x++; continue; }
                int start = x;
                while (x < w && at(x,y) == LIGHT) x++;
                if (x-start < w*.55 || x < w*.85) continue;
                int thin = 0, thumb = 0;
                int pad = Math.max(4,Math.min(w,h)/64);
                for (int i = start; i < x; i++) {
                    if (at(i,y-pad) != LIGHT && at(i,y+pad) != LIGHT) thin++;
                    else if (at(i,y-pad) == LIGHT && at(i,y+pad) == LIGHT) thumb++;
                }
                if (thin < .86*(x-start) || thumb < 2 || thumb > w/12) continue;
                int controls = 0;
                for (int j = y + 2*pad; j < h; j++)
                    for (int i = 0; i < w/4; i++) if (at(i,j) == LIGHT && ++controls >= 24)
                        return y - pad;
            }
        }
        return h;
    }

    private Miss miss = Miss.HEAD;
    enum Guard { FAINT, EYE, BODY, EXTRA, DENSE, SHAPE }
    private Guard guard;
    private java.util.function.Consumer<String> veto;
    // Null unless diagnostics or a candidate were requested. Record the
    // furthest failed check without retaining any frame details.
    private Miss bodyStage;

    private void stoppedAt(Miss stage) {
        if (bodyStage != null && stage.ordinal() > bodyStage.ordinal()) bodyStage = stage;
    }

    private static final class Part {
        final int x, y, w, h, count;
        Part(int x, int y, int w, int h, int count) {
            this.x=x; this.y=y; this.w=w; this.h=h; this.count=count;
        }
        int cx() { return x+(w-1)/2; }
        int cy() { return y+(h-1)/2; }
    }

    private String find(int[] pixels, int stride, int offset, java.util.function.Consumer<String> candidate) {
        int[] queue = new int[w*h];
        // Only the component walk distinguishes visited light pixels.
        // remap() overwrites the complete mask before a second exposure pass.
        try {
            int controls = controlsTop();
            ArrayList<Part> weakFaces = new ArrayList<>();
            ArrayList<Part> glyphs = new ArrayList<>(), heads = new ArrayList<>();
            ArrayList<Part> faint = new ArrayList<>(), letters = new ArrayList<>();
            for (int p = 0; p < mask.length; p++) {
                if (mask[p] != LIGHT) continue;
                int count = 1, left = w, top = h, right = 0, bottom = 0;
                queue[0] = p;
                mask[p] = VISITED;
                for (int i = 0; i < count; i++) {
                    int q = queue[i], x = q%w, y = q/w;
                    left = Math.min(left,x); right = Math.max(right,x);
                    top = Math.min(top,y); bottom = Math.max(bottom,y);
                    for (int k = 0; k < 4; k++) {
                        int n = k == 0 ? q-w : k == 1 ? q+w : k == 2 ? q-1 : q+1;
                        if (n < 0 || n >= mask.length || (k == 2 && x == 0) || (k == 3 && x == w-1)
                                || mask[n] != LIGHT) continue;
                        mask[n] = VISITED;
                        queue[count++] = n;
                    }
                }
                int dx = right-left+1, dy = bottom-top+1;
                if (top >= controls) {
                    // Do not let the timeline mask a second outlined head.
                    if (Math.min(dx,dy) >= 10 && dx <= 1.95*dy && dy <= 1.38*dx
                            && count >= .48*dx*dy && count <= .88*dx*dy
                            && outlinedHead((left+right)/2,(top+bottom)/2,dx,dy)) {
                        miss = Miss.MULTIPLE;
                        return "";
                    }
                    continue;
                }
                // A seek thumb can protrude above the previously verified rail.
                if (controls < h && bottom >= controls && dx == w && dy <= .10*h
                        && top >= .8*h && count < .65*dx*dy) continue;
                if (right == w-1 && bottom < h-1 && top > .56*h && dy >= 12
                        && dx >= .47*dy && dx <= dy && dy <= h/3
                        && pad(pixels, stride, offset, left, top, dy)) continue;
                // A second figure may have no complete skeleton in this
                // band. Do not discard substantial clipped components.
                if ((left == 0 || top < 2 || right == w-1 || bottom == h-1)
                        && count >= 16 && Math.max(dx,dy) >= 6) {
                    if (top >= 2 && bottom < h/2 && dx >= .07*w
                            && backdrop(queue,count,pixels,stride,offset)) continue;
                    miss = top < 2 ? Miss.TOP : bottom == h-1 ? Miss.BOTTOM
                            : dx >= 5*dy ? Miss.EDGE_STRIP : dy <= 12 ? Miss.EDGE_PATCH : Miss.EDGE;
                    return "";
                }
                if (top >= .46*h && dx >= 7 && dy >= 4
                        && dy <= .16*h && dx >= .74*dy && dx <= 2*dy
                        && count >= .59*dx*dy && count <= .93*dx*dy
                        && possibleSmallFace(left,top,dx,dy)) {
                    Part item = new Part(left,top,dx,dy,count);
                    if (!letterCounter(item)) {
                        if (weakFaces.size() >= 24) { miss = Miss.CROWD; return ""; }
                        weakFaces.add(item);
                        if (weakFaces.size() > 1) guard = Guard.FAINT;
                    }
                }
                // Keep sign lettering separate from the lower caption and
                // small-body checks, which use a different range of shapes.
                if (dy >= 6 && dy <= .20*h && dx <= .24*h && count >= 12 && letters.size() < 97)
                    letters.add(new Part(left,top,dx,dy,count));
                if (top >= .40*h && top <= .90*h && dy >= 6 && dy <= .16*h
                        && dx <= .20*h && count >= 8 && glyphs.size() < 97)
                    glyphs.add(new Part(left,top,dx,dy,count));
                if (Math.min(dx,dy) < 10 || Math.max(dx,dy) > Math.min(w,h)/4
                        // A dark fringe can hide the upper part of a face.
                        || dx > 1.95*dy || dy > 1.38*dx || count < .47*dx*dy || count > .88*dx*dy
                        // One column of ink can still close the outline. A
                        // second head here must also veto a single-person read.
                        || left < 1 || top < 2 || right >= w-1 || bottom >= h-2) continue;
                int cx = (left+right)/2, cy = (top+bottom)/2;
                if (Math.min(dx,dy) < 11 || !outlinedHead(cx,cy,dx,dy)) {
                    if (dx <= 18 && dy <= 18 && dx <= h*.085 && dy <= h*.085
                            && dx >= .8*dy && dx <= 1.24*dy && count >= .64*dx*dy
                            && faintFace(left,top,dx,dy)) {
                        if (faint.size() >= 12) { miss = Miss.CROWD; return ""; }
                        faint.add(new Part(left,top,dx,dy,count));
                    }
                    continue;
                }
                if (Math.abs(cx-w/2) <= w/6 && dx >= 19 && dx >= .89*dy && dx <= 1.11*dy
                        && count >= .56*dx*dy && count <= .80*dx*dy && playIcon(cx,cy,dx)) continue;
                heads.add(new Part(left,top,dx,dy,count));
                if (heads.size() > 24) { miss = Miss.CROWD; return ""; }
            }
            for (Part face : faint) {
                if (glyphs.size() > 96 || hasBody(face,glyphs,controls)) {
                    miss = Miss.FAINT;
                    return "";
                }
            }
            // A line is only recognizable after all its letters have been
            // examined. Do not erase neighbouring pixels or an actual figure.
            if (!faint.isEmpty()) guard = Guard.FAINT;
            Part first = null;
            String answer = "";
            String pending = null;
            Part actor = null, extra = null;
            ArrayList<Part> eyes = new ArrayList<>();
            for (Part p : heads) {
                // A small dark opening can lower a marker's fill ratio.
                // A borderline component can veto a read, not authorize one.
                if (bodyStage != null) bodyStage = Miss.BODY_FILL;
                String pose = p.count < .48*p.w*p.h ? "" : fromHead(p.cx(),p.cy(),(p.w+p.h)/2);
                // Record eye-like gaps even in a filtered component. Check
                // every such gap against its row before asking the verifier.
                // Leg evidence or an incomplete search still vetoes it.
                if ((candidate != null || sceneSide != 0) && guard == null && pose.isEmpty()) {
                    if (hasEyeHole(p)) {
                        if (sceneSide != 0) guard = Guard.EYE;
                        else eyes.add(p);
                    }
                    if (bodyStage != Miss.BODY_FILL && bodyStage != Miss.BODY_FOOT
                            && bodyStage != Miss.BODY_LEG) guard = Guard.BODY;
                }
                if (pose.isEmpty() && (captionLetter(p,glyphs) || solidMarker(p)
                        || signLetter(p,letters) || shadedMarker(p,pixels,stride,offset))) continue;
                // A third surviving component vetoes the hypothesis, even
                // when it has the same pose. Preserve the original miss.
                if (pending != null) { guard = Guard.EXTRA; return ""; }
                if (first != null) {
                    miss = !pose.isEmpty() && !answer.isEmpty() ? Miss.MULTIPLE_BODY
                            : otherCandidate(pose.isEmpty() ? p : first);
                    if (bodyStage != null && miss == Miss.MULTIPLE_LOW)
                        miss = pose.isEmpty() && answer.isEmpty() ? Miss.MULTIPLE_LOW_NONE : Miss.MULTIPLE_LOW_ONE;
                    if (miss == Miss.MULTIPLE_LOW_ONE && veto != null)
                        veto.accept(pose.isEmpty() ? answer : pose);
                    if (candidate == null || guard != null || miss != Miss.MULTIPLE_LOW_ONE) return "";
                    // A dense cap or fringe may be a partly covered face.
                    // Require a broad central hole or a sparse glyph shape.
                    extra = pose.isEmpty() ? p : first;
                    actor = pose.isEmpty() ? first : p;
                    // Tiny faces do not preserve the difference between a pupil
                    // and a glyph. Do not request verification at that scale.
                    if (Math.min(w,h) < 352 || (!weakFaces.isEmpty() && !sameHead(weakFaces.get(0), actor))) {
                        guard = Guard.FAINT;
                        return "";
                    }
                    if (eyes.isEmpty() && !letterCounter(extra)) {
                        if (extra.count >= .60*extra.w*extra.h) { guard = Guard.DENSE; return ""; }
                        if (!glyph(extra)) { guard = Guard.SHAPE; return ""; }
                    }
                    pending = pose.isEmpty() ? answer : pose;
                    continue;
                }
                first = p;
                miss = bodyStage == null ? Miss.BODY : bodyStage;
                answer = pose;
            }
            if (pending != null) {
                if (guard == null && !eyes.isEmpty()) {
                    if (!subtitlePart(extra,actor,glyphs,controls)) guard = Guard.EYE;
                    for (Part q : eyes) {
                        if (q != extra && !subtitlePart(q,actor,glyphs,controls)) guard = Guard.EYE;
                    }
                }
                if (guard == null) candidate.accept(pending);
                return "";
            }
            if (!answer.isEmpty()) {
                for (Part q : weakFaces) {
                    if (sameHead(q,first)) continue;
                    // A general scene question has no explicit drawing to
                    // select. Keep its local path stricter than a pose request.
                    if (sceneSide != 0 || !subtitlePart(q,first,glyphs,controls)) {
                        miss = Miss.FAINT;
                        return "";
                    }
                }
            }
            return answer;
        } finally {
            Arrays.fill(queue,0);
        }
    }

    private static boolean sameHead(Part a, Part b) {
        return a.x == b.x && a.y == b.y && a.w == b.w && a.h == b.h;
    }

    // Independent veto for small round components, including dim eye marks
    // and cropped faces that the ordinary head filter does not count.
    private boolean possibleSmallFace(int x, int y, int width, int height) {
        int outside = 0, holes = 0, center = 0;
        for (int v = 0; v < height; v++) for (int u = 0; u < width; u++) {
            double a = (u+.5)/width-.5, b = (v+.5)/height-.5, d = a*a+b*b;
            if (at(x+u,y+v) == LIGHT) {
                if (d > .28) outside++;
            } else if (d < .12) holes++;
            if (d < .12) center++;
        }
        return outside <= .11*width*height && holes < .32*center && (holes > 0 || height < 12);
    }

    private boolean subtitlePart(Part p, Part actor, ArrayList<Part> row, int controls) {
        if (p.h > .90*actor.h || p.w > 1.15*actor.w || p.h > .095*h || p.cy() < .54*h
                || p.count > .68*p.w*p.h || !glyph(p) || row.size() > 96 || hasBody(p,row,controls))
            return false;
        int peers = 0, strong = 0;
        boolean near = false;
        for (Part q : row) {
            int dist = Math.abs(q.cx()-p.cx());
            if (dist < .55*p.h || dist > 10*p.h || q.h < .70*p.h || q.h > 1.6*p.h
                    || q.w < .22*p.h || q.w > 1.8*p.h || Math.abs(q.cy()-p.cy()) > .39*p.h)
                continue;
            peers++;
            if (Math.max(q.x-p.x-p.w,p.x-q.x-q.w) <= .48*p.h) near = true;
            if (glyph(q)) strong++;
            if (peers >= 4 && near && strong >= 2) return true;
        }
        return false;
    }

    // A horizontal backdrop may reach both sides but stop at the
    // character's outline. Check both margins and most of every
    // affected scanline in all three channels. Do not remove pixels.
    private boolean backdrop(int[] queue, int count, int[] pixels, int stride, int offset) {
        for (int i=0; i<count; i++) {
            int edge = queue[i]%w;
            if (edge != 0 && edge != w-1) continue;
            int y = queue[i]/w, start = offset+y*stride, base = pixels[start], same = 0;
            for (int x=0; x<w; x++) {
                int color = pixels[start+x];
                if (at(x,y) == LIGHT && Math.abs((base&255)-(color&255)) <= 10
                        && Math.abs(((base>>>8)&255)-((color>>>8)&255)) <= 10
                        && Math.abs(((base>>>16)&255)-((color>>>16)&255)) <= 10) same++;
                else if (x < .07*w || w-1-x < .07*w) return false;
            }
            if (same < .70*w || (same < w && w-same < 10)) return false;
        }
        return true;
    }

    // Solid arrows can satisfy a radial outline check. Require a single
    // solid run on every row, a filled center and no eye holes.
    private boolean solidMarker(Part p) {
        if (p.count > .56*p.w*p.h || Math.min(p.w,p.h) < 19) return false;
        int previous = 0, wider = 0, narrower = 0;
        for (int y=p.y; y<p.y+p.h; y++) {
            int x = p.x, end = x+p.w;
            while (x < end && at(x,y) != LIGHT) x++;
            if (x == end) return false;
            int left = x;
            while (x < end && at(x,y) == LIGHT) x++;
            int width = x-left;
            while (x < end) if (at(x++,y) == LIGHT) return false;
            if (Math.abs(y-p.cy()) <= p.h/8 && at(p.cx(),y) != LIGHT) return false;
            if (y > p.y+.12*p.h && y < p.y+.88*p.h) {
                if (y < p.cy() && width-previous > .24*p.w) wider++;
                if (y > p.cy() && previous-width > .24*p.w) narrower++;
            }
            previous = width;
        }
        return wider == 1 && narrower == 1;
    }

    // Fixed diagnostics only. Never record the pixels or exact location.
    private Miss otherCandidate(Part part) {
        if (part.cy() >= .62*h) return Miss.MULTIPLE_LOW;
        return Math.abs(part.cx()-w/2) <= w/6 ? Miss.MULTIPLE_CENTER : Miss.MULTIPLE;
    }

    // A circular letter can resemble a face. Walk consecutive shapes of
    // matching height in both directions, stopping at gaps between words.
    private boolean signLetter(Part p, ArrayList<Part> letters) {
        if (letters.size() > 96 || p.h > .16*h || p.w > 1.8*p.h
                || (!glyph(p) && !letterCounter(p)) || hasEyeHole(p)) return false;
        int peers = 0, strong = 0, span = p.w;
        for (int direction = -1; direction <= 1; direction += 2) {
            int bound = direction < 0 ? p.x : p.x+p.w;
            for (int i = 0; i < 6; i++) {
                Part nearest = null;
                int best = 1+(int)(.45*p.h);
                for (Part q : letters) {
                    int gap = direction < 0 ? bound-q.x-q.w : q.x-bound;
                    if (gap < 0 || gap >= best || q.w < .14*p.h || q.w > 2.15*p.h
                            || Math.abs(q.y-p.y) > .17*p.h
                            || Math.abs(q.y+q.h-p.y-p.h) > .16*p.h) continue;
                    nearest = q;
                    best = gap;
                }
                if (nearest == null) break;
                peers++;
                if (glyph(nearest)) strong++;
                span += best+nearest.w;
                if (strong >= 2 && (peers >= 4 || (peers >= 3 && span > 4.5*p.h))) return true;
                bound = direction < 0 ? nearest.x : nearest.x+nearest.w;
            }
        }
        return false;
    }

    // Small enclosed marks on a round face must survive even when
    // antialiasing makes them grey and the neighbouring letters align.
    private boolean hasEyeHole(Part p) {
        if (p.w > 1.35*p.h || p.h > 1.35*p.w) return false;
        int end = p.x+p.w;
        for (int y = p.y+p.h/5; y < p.y+4*p.h/5; y++) {
            for (int x = p.x+1; x < end-1; x++) {
                if (at(x,y) == LIGHT || at(x-1,y) != LIGHT) continue;
                int left = x;
                while (x < end && at(x,y) != LIGHT) x++;
                if (x >= end || x-left > .32*p.w) continue;
                int mid = (left+x)/2;
                if (Math.abs(mid-p.cx()) > .29*p.w) continue;
                int top = y, bottom = y;
                while (top >= p.y && at(mid,top) != LIGHT) top--;
                while (bottom < p.y+p.h && at(mid,bottom) != LIGHT) bottom++;
                if (top >= p.y && bottom < p.y+p.h && bottom-top-1 <= .36*p.h) return true;
            }
        }
        return false;
    }

    private boolean letterCounter(Part p) {
        if (Math.min(p.w,p.h) < 13) return false;
        int r = Math.max(1,(int)(.11*Math.min(p.w,p.h)));
        for (int y = p.cy()-r; y <= p.cy()+r; y++) for (int x = p.cx()-r; x <= p.cx()+r; x++)
            if (at(x,y) != INK) return false;
        return true;
    }

    // A dark background can look like the rim of a partly covered button.
    // Require one solid run in both axes. A dark contour separating the
    // object from its surroundings is evidence against a flat overlay.
    private boolean shadedMarker(Part p, int[] pixels, int stride, int offset) {
        if (Math.min(p.w,p.h) < 24 || p.count > .71*p.w*p.h
                || p.w > 1.45*p.h || p.h > 1.45*p.w) return false;
        int adjacent = 0, contrast = 0;
        for (int y = p.y; y < p.y+p.h; y++) {
            int start = p.x, end = p.x+p.w;
            while (start < end && at(start,y) != LIGHT) start++;
            int x = start;
            while (x < end && at(x,y) == LIGHT) x++;
            for (int i = x; i < end; i++) if (at(i,y) == LIGHT) return false;
            for (int direction = -1; direction <= 1; direction += 2) {
                int edge = direction < 0 ? start : x-1;
                int a = edge+2*direction, b = edge+Math.max(6,p.w/6)*direction;
                if (a < 0 || b < 0 || a >= w || b >= w || at(a,y) != INK || at(b,y) == LIGHT) continue;
                int row = offset+stride*y;
                int near = pixels[row+a], far = pixels[row+b];
                adjacent++;
                if ((far&255)-(near&255) >= 13 || ((far>>>8)&255)-((near>>>8)&255) >= 13
                        || ((far>>>16)&255)-((near>>>16)&255) >= 13) contrast++;
            }
        }
        for (int x = p.x; x < p.x+p.w; x++) {
            int runs = 0;
            for (int y = p.y; y < p.y+p.h; y++)
                if (at(x,y) == LIGHT && (y == p.y || at(x,y-1) != LIGHT) && ++runs > 1) return false;
        }
        return adjacent >= p.h && contrast < adjacent*.11;
    }

    // A small face beside captions is still a face. Require both a glyph
    // shape and several independent shapes on the same baseline.
    private boolean captionLetter(Part p, ArrayList<Part> row) {
        if (p.y < .48*h || p.y+p.h > .99*h || p.h > .125*h || p.w > 1.6*p.h
                || row.size() > 96 || !glyph(p)) return false;
        int height = p.h, left = p.x, right = p.x+p.w-1, top = p.y;
        int aligned = 0;
        for (Part other : row) {
            int distance = Math.abs(2*other.x+other.w-2*p.x-p.w);
            // A disconnected radical may be half as high as its neighbours
            // and aligned with the top or bottom of their shared text line.
            if (distance < .50*height || distance > 17*height || other.h < .58*height
                    || other.h > 2.25*height || other.w > 2.3*height || other.w < .14*height
                    || Math.abs(2*other.y+other.h-2*p.y-p.h) > 1.35*height) continue;
            if (++aligned >= 4) return true;
        }
        // Characters split across multiple strokes may only be separable
        // by the blank columns between them.
        int nearby = 0;
        for (int direction : new int[]{-1,1}) {
            int start = direction < 0 ? left : right, width = 0, lo = height, hi = 0;
            for (int i = 1; i <= height*7; i++) {
                int x = start+i*direction;
                if (x < 0 || x >= w) break;
                boolean ink = false;
                for (int j = -height/4; j < height+height/4; j++) {
                    if (at(x,top+j) != LIGHT) continue;
                    lo = Math.min(lo,j);
                    hi = Math.max(hi,j);
                    ink = true;
                }
                if (ink) { width++; continue; }
                if (width >= .14*height && width <= 1.6*height && lo <= .25*height
                        && hi+1 >= .75*height && hi-lo+1 <= 1.4*height) nearby++;
                width = 0;
                lo = height;
                hi = 0;
            }
        }
        return nearby >= 4;
    }

    private boolean glyph(Part p) {
        int outside = 0, stems = 0, corners = 0, center = 0, hollow = 0;
        for (int y = 0; y < p.h; y++) {
            int run = 0;
            for (int x = 0; x < p.w; x++) {
                boolean light = at(p.x+x,p.y+y) == LIGHT;
                double dx = (x+.5)/p.w-.5, dy = (y+.5)/p.h-.5;
                if (light && dx*dx+dy*dy > .28) outside++;
                if (dx*dx+dy*dy < .05) { center++; if (!light) hollow++; }
                if (light && Math.abs(dx) > .36 && Math.abs(dy) > .36) corners++;
                run = light ? run+1 : 0;
                if (Math.abs(dy) > .39 && run > .66*p.w) stems++;
            }
        }
        for (int x = 0; x < p.w; x++) {
            if (x >= .11*p.w && x < .89*p.w) continue;
            int run = 0;
            for (int y = 0; y < p.h; y++) {
                run = at(p.x+x,p.y+y) == LIGHT ? run+1 : 0;
                if (run > .66*p.h) stems++;
            }
        }
        // A heavy, square glyph has more ink outside the circumscribed
        // face ellipse than an antialiased round head of the same size.
        int area = p.w*p.h;
        return (outside >= Math.max(5,.019*area) && (p.count < .67*area || outside > .038*area))
                || (p.count <= .66*p.w*p.h && (stems >= 2 || corners >= 4 || hollow > .59*center))
                || (corners >= .026*p.w*p.h && stems >= 4);
    }

    // A play icon has a single flat left edge and a tip at mid-height.
    // Additional marks (eyes or a mouth) disqualify the icon.
    private boolean playIcon(int cx, int cy, int d) {
        int radius = (int)Math.round(.13*d);
        int min = d, max = -d, tip = 0, shoulders = -d;
        for (int y = -radius; y <= radius; y++) {
            int start = d, end = -d;
            for (int x = -d/3; x <= d/3; x++) {
                if (at(cx+x,cy+y) != INK) continue;
                if (end != -d && end+1 != x) return false;
                start = Math.min(start,x);
                end = x;
            }
            if (start > -.04*d || start < -.22*d || end <= start) return false;
            min = Math.min(min,start);
            max = Math.max(max,start);
            if (y == 0) tip = end;
            if (Math.abs(y) == radius) shoulders = Math.max(shoulders,end);
        }
        if (max-min > Math.max(2,.065*d) || tip < .12*d || tip-shoulders < .09*d) return false;
        for (int y = -d/3; y <= d/3; y++) for (int x = -d/3; x <= d/3; x++) {
            if (x*x+y*y > .14*d*d || at(cx+x,cy+y) != INK) continue;
            if (x < min-2 || x > tip+2-1.1*Math.abs(y) || Math.abs(y) > .29*d) return false;
        }
        return true;
    }

    // A cropped gamepad must still have both concentric tones. A circular
    // edge alone would also match a face whose eyes are outside the frame.
    private boolean pad(int[] pixels, int stride, int offset, int left, int top, int height) {
        double r = height*.5, cx = left+r;
        int rows = 0, arc = 0, core = 0, ring = 0, inner = 0, outer = 0;
        for (int j = 0; j < height; j++) {
            double dy = j+.5-r;
            if (Math.abs(dy) > .92*r) continue;
            int start = left;
            while (start < w && at(start,top+j) != LIGHT) start++;
            double expected = cx-Math.sqrt(r*r-dy*dy);
            if (Math.abs(start-expected) < Math.max(1.9,r*.125)) arc++;
            rows++;
            for (int x = left; x < w; x++) {
                double dx = x+.5-cx, distance = (dx*dx+dy*dy)/(r*r);
                if (distance > .8) continue;
                if (at(x,top+j) == INK) return false;
                int brightness = (pixels[offset+(top+j)*stride+x] >>> 8) & 255;
                if (distance <= .112) { core += brightness; inner++; }
                if (distance >= .34 && distance <= .625) { ring += brightness; outer++; }
            }
        }
        return arc >= .87*rows && inner >= 8 && outer >= 12
                && core/(double)inner-ring/(double)outer >= 24;
    }

    // At small scales antialiased eyes can be grey rather than ink. Such
    // a component can veto a single-person answer, never authorize one.
    private boolean faintFace(int left, int top, int width, int height) {
        double cx = left+(width-1)*.5, cy = top+(height-1)*.5;
        int holes = 0;
        for (int y = top; y < top+height; y++) for (int x = left; x < left+width; x++) {
            double dx = (x-cx)/width, dy = (y-cy)/height;
            if (dx*dx+dy*dy < .105 && at(x,y) != LIGHT) holes++;
        }
        return holes >= 1 && rim(cx,cy,width,height) >= 16;
    }

    private boolean hasBody(Part face, ArrayList<Part> parts, int controls) {
        // A verified rail may hide the legs. Require a separate possible
        // torso near the rail, since caption letters can resemble small faces.
        int size = face.h;
        boolean clipped = controls < h && controls - face.y >= 1.35*size
                && controls - face.y <= 3.3*size;
        for (Part p : parts) {
            int gap = p.y-face.y;
            if (clipped && gap >= .65*size && gap <= 2*size && Math.abs(p.x-face.x) <= 2.7*size
                    && p.w >= .55*size && p.h >= .65*size && Math.max(p.w,p.h) < 2.55*size
                    && p.y+p.h >= controls-size) return true;
            if (Math.abs(p.x-face.x) <= 3.5*face.h && gap >= 1.35*face.h && gap <= 3.3*face.h
                    && p.h >= 1.3*face.h && p.h <= 3.3*face.h && p.w >= .35*face.h
                    && p.w <= 1.35*face.h && p.h >= 1.5*p.w) return true;
        }
        return false;
    }

    private int rim(double x, double y, int dx, int dy) {
        int hits = 0;
        for (int i = 0; i < COS.length; i++) {
            for (double r = .45; r <= .69; r += .03) {
                if (at((int)Math.round(x+dx*r*COS[i]),(int)Math.round(y+dy*r*SIN[i])) == INK) {
                    hits++;
                    break;
                }
            }
        }
        return hits;
    }

    // Enclosed round head, with a dark internal marking rather than a blank ball.
    private boolean outlinedHead(int x, int y, int dx, int dy) {
        if (rim(x,y,dx,dy) < 21) return false;
        int interior = 0;
        for (int j = -dy/3; j <= dy/3; j++) for (int i = -dx/3; i <= dx/3; i++)
            if (at(x+i,y+j) == INK && (double)i*i/(dx*dx) + (double)j*j/(dy*dy) < .13) interior++;
        return interior >= Math.max(2,dx*dy/125) && interior < .22*dx*dy;
    }

    private String fromHead(int cx, int cy, int d) {
        if (bodyStage != null) bodyStage = Miss.BODY_FOOT;
        int left = Math.max(1,cx-5*d), right = Math.min(w-1,cx+5*d);
        int last = Math.min(h-2,cy+7*d), attempts = 0;
        String best = "";
        for (int y = cy+5*d/4; y <= last; y++) {
            for (int x = left; x < right; x++) {
                if (at(x,y) != LIGHT || at(x-1,y) == LIGHT) continue;
                int l = x;
                while (x < right && at(x,y) == LIGHT) x++;
                int span = x-l;
                if ((x == right && at(x,y) == LIGHT) || span < d*.48 || span > d*1.55) continue;
                int base = 0;
                // A rounded sole has its dark rim at different depths. Use
                // the same scale as the leg checks, counting each column once.
                for (int i = l; i < x; i++) {
                    for (int j = 1; j <= Math.max(3,d/7); j++)
                        if (at(i,y+j) == INK) { base++; break; }
                }
                if (base < span*.65) continue;
                if (++attempts > 64) { stoppedAt(Miss.BODY_LIMIT); return ""; }
                int leg = shaft(l,x,y,d);
                if (leg < 0) { stoppedAt(Miss.BODY_LEG); continue; }
                int hip = joint(leg,y,d);
                if (hip < 0) { stoppedAt(Miss.BODY_HIP); continue; }
                double length = Math.hypot(leg-cx,hip-cy);
                if (length < d*1.55 || length > d*4.2 || hip < cy-.6*d) {
                    stoppedAt(Miss.BODY_LENGTH);
                    continue;
                }
                if (!torso(cx,cy,leg,hip,d,length)) { stoppedAt(Miss.BODY_TORSO); continue; }
                double ratio = Math.abs(leg-cx)/length;
                String pose;
                if (ratio <= .17) pose = PHRASES[0];
                else if (ratio > .965) pose = PHRASES[1];
                else if (ratio >= .40 && ratio < .94) pose = PHRASES[cx < leg ? 2 : 3];
                else { stoppedAt(Miss.BODY_ANGLE); continue; }
                if (!best.isEmpty() && !best.equals(pose)) { stoppedAt(Miss.BODY_CONFLICT); return ""; }
                // The player crop includes 10% of the other half (one
                // sixth of this band). Require the entire figure in the
                // named half, large enough to exclude small corner icons.
                if (sceneSide != 0 && (d < .065*h || length+y-hip < .37*h
                        || Math.min(cx,leg) < .075*w || Math.max(cx,leg) > .925*w
                        || (sceneSide > 0 ? Math.min(cy-d/2,hip) < (h+5)/6 : y > 5*h/6)))
                    prominent = false;
                best = pose;
            }
        }
        return best;
    }

    // Follow the leg to the transverse outline below the torso. A fixed
    // leg-to-head ratio easily confuses a long leg with a tilted upper body.
    private int joint(int leg, int bottom, int d) {
        int radius = Math.max(1,d/14);
        for (int y = bottom - d*5/4; y > Math.max(0,bottom-d*13/4); y--) {
            int edge = 0;
            for (int x = leg-radius; x <= leg+radius; x++) if (at(x,y) == INK) edge++;
            if (edge > radius) return y-d/4;
        }
        return -1;
    }

    // A foot must extend beyond a straight, outlined vertical leg.
    private int shaft(int l, int r, int bottom, int d) {
        int sum = 0;
        for (int k = 0; k < 4; k++) {
            int y = bottom - (6+3*k)*d/10, start = l;
            while (start < r && at(start,y) != LIGHT) start++;
            if (start == r) return -1;
            int end = start;
            while (start > 0 && at(start-1,y) == LIGHT) start--;
            while (end < w && at(end,y) == LIGHT) end++;
            int middle = (start+end-1)/2;
            if (end-start < .16*d || end-start > .75*d || end-start > (r-l)*.84
                    || start < l-d/6 || end > r+d/6
                    || (at(start-1,y) != INK && at(start-2,y) != INK)
                    || (at(end,y) != INK && at(end+1,y) != INK)
                    || (k > 0 && Math.abs(middle-sum/k) > .15*d)) return -1;
            sum += middle;
        }
        return sum/4;
    }

    private boolean torso(int cx, int cy, int hipX, int hipY, int d, double length) {
        double dx = (hipX-cx)/length, dy = (hipY-cy)/length;
        int sections = 0;
        for (int j = 3; j <= 8; j++) {
            int lo = d, hi = -d, count = 0, dark = 0;
            for (int i = -d; i <= d; i++) {
                int x = (int)Math.round(cx+dx*length*j/10.0-dy*i);
                int y = (int)Math.round(cy+dy*length*j/10.0+dx*i);
                byte c = at(x,y);
                if (c == INK) dark++;
                if (c != LIGHT) continue;
                lo = Math.min(lo,i); hi = Math.max(hi,i); count++;
            }
            if (count >= d*.26 && hi-lo < d*1.42 && Math.abs(hi+lo) < .85*d && dark >= 2) sections++;
        }
        return sections >= 5;
    }
}
