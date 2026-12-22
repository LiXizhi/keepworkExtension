package com.keepwork.mobile;

/** Conservative bounds of a single video frame in packed Bitmap.getPixels order. */
final class VideoBounds {
    final int x, y, width, height;

    private VideoBounds(int x, int y, int width, int height) {
        this.x = x;
        this.y = y;
        this.width = width;
        this.height = height;
    }

    static VideoBounds inspect(int[] argb, int width, int height) {
        return inspect(argb, width, height, false);
    }

    static VideoBounds figure(int[] argb, int width, int height) {
        return figure(argb, width, height, null);
    }

    static VideoBounds figure(int[] argb, int width, int height,
                              java.util.function.Consumer<String> diagnostic) {
        VideoBounds base = inspect(argb, width, height, true);
        if (base.y != 0 || base.x != 0 || width < 96 || height < 192 || height <= width
                || argb == null || (long)width*height != argb.length) return base;

        // Some players place their timeline and corner controls in the
        // letterbox. These bounds apply only to line-art pose questions.
        int inset = height / 10;
        int[] rail = track(argb,width,height,inset);
        if (rail == null || !playerControls(argb, width, height, inset, rail)) {
            if (diagnostic != null) diagnostic.accept(rail == null ? "rail" : "icons");
            return base;
        }
        int top = inset + margin(argb, inset*width, width, height-2*inset, 1, width);
        int bottom = inset + margin(argb, (height-inset-1)*width, -width, height-2*inset, 1, width);
        int trim = Math.min(top, bottom);
        if (trim-inset < height/16 || Math.abs(top-bottom) > trim/10
                || height-top-bottom < Math.max(160, height/3)
                || !figureEdge(argb,top*width,width,width)
                || !figureEdge(argb,(height-bottom-1)*width,-width,width)) {
            if (diagnostic != null) diagnostic.accept("margin");
            return base;
        }
        return new VideoBounds(0,trim,width,height-2*trim);
    }

    // Look for one thin continuous track, including dim unplayed pixels
    // and the antialiasing above and below the bright track core.
    private static int[] track(int[] p, int w, int h, int inset) {
        int first = -1, last = -1, core = -1;
        for (int y=h-inset; y<h; y++) {
            int run=0, longest=0, bright=0, highlights=0;
            for (int x=0; x<w; x++) {
                int g = (p[y*w+x] >>> 8)&255;
                if (g == 0) run=0;
                else longest=Math.max(longest,++run);
                if (g >= 40) bright++;
                if (g >= 128) highlights++;
            }
            if (longest < .8*w) continue;
            if (first < 0) first=y;
            else if (y != last+1) return null;
            last=y;
            if (bright >= .65*w && highlights >= 4) core=y;
        }
        if (core < 0 || last < h-inset/2 || last-first >= Math.max(3,inset/10)) return null;
        // Only a compact solid thumb may extend below the rail. Both
        // halves must be aligned across it and taper towards the tips.
        int radius = Math.min(w/24,inset/8), mid = -1, depth=0, widest=0, tip=0;
        int white = 0, dots = 0;
        for (int y=last+1; y<h; y++) {
            int l=w, r=-1;
            for (int x=0; x<w; x++) if (p[y*w+x] != 0xff000000) {
                dots++;
                if ((p[y*w+x]&255) >= 128) white++;
                if (r >= 0 && r+1 != x) return null;
                l=Math.min(l,x);
                r=x;
            }
            if (r < 0) continue;
            if (y != last+depth+1 || ++depth > radius || r-l > 2*radius) return null;
            if (mid < 0) mid=(l+r)/2;
            if (Math.abs(l+r-2*mid)>3 || (p[y*w+mid]&255) < 8) return null;
            tip = r-l+1;
            widest = Math.max(widest,tip);
        }
        if (depth > 0) {
            if (depth>=3 && tip >= .9*widest) return null;
            int above = 0;
            for (int y=first-1; y>=first-depth-2; y--) {
                if (p[y*w+mid] == 0xff000000) break;
                int l=mid, r=mid;
                while (l>0 && p[y*w+l-1]!=0xff000000) l--;
                while (r<w-1 && p[y*w+r+1]!=0xff000000) r++;
                if (Math.abs(l+r-2*mid)>3 || r-l>2*radius) return null;
                for (int x=l; x<=r; x++) {
                    dots++;
                    if ((p[y*w+x]&255) >= 128) white++;
                }
                for (int x=0; x<w; x++)
                    if ((x<l || x>r) && p[y*w+x]!=0xff000000) return null;
                above++;
            }
            if (above == 0 || Math.abs(above-depth)>2 || white < .73*dots
                    || widest < .72*(above+depth) || widest > 1.65*(above+depth+last-first+1)) return null;
            first -= above;
        }
        return new int[]{first,last+depth};
    }

    // Require monochrome controls and retain the black gap check even
    // when a suitable track is found.
    private static boolean playerControls(int[] p, int w, int h, int inset, int[] rail) {
        int buttons = 0, ink = 0;
        int topStart = h, bottomStart = h;
        for (int row = 0; row < 2*inset; row++) {
            int y = row < inset ? row : h-2*inset+row;
            int marks = 0;
            boolean center = false, occupied = false;
            for (int x = 0; x < w; x++) {
                int c = p[y*w+x];
                if (c == 0xff000000) continue;
                int r = (c >>> 16)&255, g = (c >>> 8)&255, b = c&255;
                if ((c >>> 24) != 255 || Math.max(r,Math.max(g,b))-Math.min(r,Math.min(g,b)) > 6)
                    return false;
                if (row < inset && x > w/6 && x < w-w/6) return false;
                if (x >= w/3 && x < w-w/3) center = true;
                occupied = true;
                ink++;
                if (g >= 128) marks++;
            }
            if (!occupied) continue;
            if (row < inset) {
                topStart = Math.min(topStart,y);
                if (y-topStart >= inset/3) return false;
                continue;
            }
            if (y<rail[0] || y>rail[1]) {
                // Outside the rail only a single compact row of corner
                // controls is expected. Never drop a dark panel or figure.
                if (center || y>rail[1]) return false;
                bottomStart = Math.min(bottomStart,y);
                if (y-bottomStart >= inset/3) return false;
                if (marks >= 4) buttons++;
            }
        }
        return ink < w*inset/4 && buttons >= 3;
    }

    private static VideoBounds inspect(int[] argb, int width, int height, boolean figure) {
        VideoBounds full = new VideoBounds(0, 0, width, height);
        if (argb == null || width < 32 || height < 32 || (long) width * height != argb.length)
            return full;

        int top = margin(argb, 0, width, height, 1, width);
        int bottom = margin(argb, argb.length - width, -width, height, 1, width);
        int left = margin(argb, 0, 1, width, width, height);
        int right = margin(argb, width - 1, -1, width, width, height);
        int w = width - left - right, h = height - top - bottom;
        // An empty frame, a small logo on black, or only a thin strip of light.
        if (w < 32 || h < 32 || 8L * w * h < argb.length) return full;

        // An odd display size may leave one extra pixel. Keep it on the longer side.
        int x = paired(left, right), y = paired(top, bottom);
        // In portrait a player can be offset by a system inset. Accept
        // only thick, almost equal letterboxes with both transitions
        // validated below. Preserve any extra rows on the longer side.
        int shorter = Math.min(top, bottom);
        if (figure && height > width && y == 0 && shorter >= height / 12
                && Math.abs(top - bottom) <= shorter / 10) y = shorter;
        int first = top * width + left;
        if (x != 0 && !(edge(argb, first, 1, width, h)
                && edge(argb, first + w - 1, -1, width, h))) x = 0;
        if (y != 0) {
            int last = first + (h - 1)*width;
            boolean portrait = figure && height > width && y >= height/12 && w == width;
            if (portrait ? !(figureEdge(argb, first, width, w) && figureEdge(argb, last, -width, w))
                    : !(edge(argb,first,width,1,w) && edge(argb,last,-width,1,w))) y = 0;
        }
        return new VideoBounds(x, y, width - 2 * x, height - 2 * y);
    }

    // Portrait pose only. Faint frames need a wider, sustained
    // transition immediately after the verified pure black letterbox.
    private static boolean figureEdge(int[] pixels, int start, int step, int width) {
        if (edge(pixels,start,step,1,width)) return true;
        for (int line=0; line<4; line++,start+=step) {
            int count = 0;
            for (int x=0; x<width; x++) {
                int c = pixels[start+x];
                if ((c>>>24) == 255 && (c&0x00f8f8f8) != 0) count++;
            }
            if (count < width*.85) return false;
        }
        return true;
    }

    // Preserve the entire width and overlap the middle by 10 percent.
    VideoBounds window(int side) {
        if ((side != -1 && side != 1) || height < 96) return this;
        int trim = height * 2 / 5;
        return new VideoBounds(x, side < 0 ? y : y + trim, width, height - trim);
    }

    // If the player couldn't be separated from the page or controls,
    // leave the original view intact. Never extrapolate from the question.
    VideoBounds sceneWindow(VideoBounds player, int side) {
        if ((side != -1 && side != 1) || player.y <= 0 || x != player.x || width != player.width
                || y > player.y || y+height < player.y+player.height) return this;
        VideoBounds target = player.window(side);
        return target != player && target.height >= 96 ? target : this;
    }

    // The measurement must fit entirely within this question's upload crop.
    boolean coversBand(VideoBounds target) {
        return x == target.x && width == target.width && y <= target.y
                && y + height >= target.y + target.height;
    }

    // This is the original upload band. Keep its inner edge for context.
    // The verified player window must fit in its entirety before trimming.
    VideoBounds forDrawing(VideoBounds player, int side) {
        if ((side != -1 && side != 1) || x != player.x || width != player.width
                || player.y <= 0 || player.height < 96) return this;
        VideoBounds target = player.window(side);
        int end = y + height, edge = player.y + player.height;
        if (target.height < 96 || !coversBand(target)) return this;
        if (side < 0 && y < player.y && end < edge)
            return new VideoBounds(x, player.y, width, end - player.y);
        if (side > 0 && y > player.y && end > edge)
            return new VideoBounds(x, y, width, edge - y);
        return this;
    }

    private static int paired(int a, int b) {
        return a >= 4 && b >= 4 && Math.abs(a - b) <= 1 ? Math.min(a, b) : 0;
    }

    // Validate every pixel of each discarded row/column. Transparent pixels,
    // near-black shadows, and even a single subtitle pixel stop the scan.
    private static int margin(int[] argb, int start, int inward, int lines, int step, int length) {
        for (int n = 0; n < lines / 2; n++, start += inward) {
            int pixel = start;
            for (int i = 0; i < length; i++, pixel += step)
                if (argb[pixel] != 0xff000000) return n;
        }
        return lines / 2;
    }

    // A line of isolated specks or a gradual fade from black is inconclusive.
    // Require a broad transition on both of the first two retained lines.
    private static boolean edge(int[] argb, int start, int inward, int step, int length) {
        for (int n = 0; n < 2; n++, start += inward) {
            int count = 0, pixel = start;
            for (int i = 0; i < length; i++, pixel += step) {
                int c = argb[pixel];
                if ((c >>> 24) == 255 && (c & 0x00e0e0e0) != 0) count++;
            }
            if (count * 3L < length) return false;
        }
        return true;
    }
}
