package com.keepwork.mobile;

import java.util.Arrays;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** A single-frame, on-device fast path. Empty means use the original frame, never guess. */
final class VideoButton {
    private static final String BUTTON =
            "(?:视频|帧)(?:画面)?(?:里面|里|中|内)?的?(?:最)?([左右][上下]角|[上下左右][方侧边面]|顶部|底部|中央|中心|中间)"
            + "的?(?:这个|那个)?(?:按钮|按键)";
    private static final Pattern COLOR = Pattern.compile(BUTTON
            + "(?:现在|当前)?的?(?:是?(?:什么|啥)颜色的?|颜色是什么|颜色是啥|颜色)(?:呢|啊|呀|吗)?$");
    private static final Pattern LABEL = Pattern.compile(BUTTON
            + "上?的?(?:(?:英文单词|英语单词|英文字母|英文|英语)(?:是(?:什么|啥))?"
            + "|(?:写着|写的|写了|是)?(?:什么|啥)(?:英文单词|英语单词|英文字母|英文))(?:呢|啊|呀|吗)?$");

    private static String region(String question, Pattern request) {
        if (!VideoQuestion.complete(question)) return "";
        Matcher m = request.matcher(question.replaceAll("[，。！？、,.?!：:\\p{Z}\\s]+",""));
        return m.find() ? m.group(1) : "";
    }

    static boolean eligible(String question) { return !region(question,COLOR).isEmpty(); }
    static boolean labelEligible(String question) { return !region(question,LABEL).isEmpty(); }

    static void warm(int[] blank, int side) { locate("中央", blank, side, side); }

    // A spoken follow-up without a video reference is a static screen
    // question. Never let this grammar authorize a read or a single frame.
    private static final Pattern SCREEN_COLOR = Pattern.compile(
            "^(?:请问|那么|那|再问一下)?(?:现在|当前)?(?:屏幕上?的?)?最?"
            + "([左右][上下]角|[上下左右][方侧边面]|顶部|底部|中央|中心|中间)"
            + "的?(?:这个|那个)?按钮的?(?:是什么颜色|是啥颜色|什么颜色|颜色是什么|颜色是啥)"
            + "(?:呢|啊|呀|吗)?[？?。]?$");

    static String screenRegion(String question) {
        if (question == null || question.length() > 64) return "";
        Matcher m = SCREEN_COLOR.matcher(question.trim().replace(" ", ""));
        return m.matches() ? m.group(1) : "";
    }

    static String screenColor(String question, int[] argb, int width, int height) {
        Candidate found = locate(screenRegion(question),argb,width,height);
        return found == null ? "" : NAMES[found.tone];
    }

    static String color(String question, int[] argb, int width, int height) {
        Candidate found = locate(region(question,COLOR),argb,width,height);
        return found == null ? "" : NAMES[found.tone];
    }

    // Return x, y, width, height in source pixels. A crop selects the visual input only.
    // Neither the shape nor the colour determines what the label says.
    static int[] labelCrop(String question, int[] argb, int width, int height) {
        return labelCrop(question, argb, width, height, null);
    }

    static int[] labelCrop(String question, int[] argb, int width, int height, int[] button) {
        Candidate found = locate(region(question,LABEL),argb,width,height);
        if (found == null) return null;
        if (button != null && button.length >= 4) {
            button[0] = found.x;
            button[1] = found.y;
            button[2] = found.width;
            button[3] = found.height;
        }
        // Half a control height keeps the surrounding outline and any unsampled edge pixels.
        int pad = found.height / 2;
        int x = Math.max(0,found.x-pad), y = Math.max(0,found.y-pad);
        int right = Math.min(width,found.x+found.width+pad);
        int bottom = Math.min(height,found.y+found.height+pad);
        return new int[]{x,y,right-x,bottom-y};
    }

    private static final class Candidate {
        final int tone, x, y, width, height;
        Candidate(int tone, int x, int y, int width, int height) {
            this.tone=tone;
            this.x=x;
            this.y=y;
            this.width=width;
            this.height=height;
        }
    }

    private static Candidate locate(String region, int[] argb, int width, int height) {
        if (region.isEmpty() || argb == null || width < 64 || height < 64 || width > 8192 || height > 8192
                || width * height != argb.length) return null;
        VideoButton scan = new VideoButton(argb,width,height);
        try { return scan.find(region); }
        finally {
            Arrays.fill(scan.grid,(byte)0);
            Arrays.fill(scan.queue,0);
        }
    }

    // Coordinates are relative to the supplied active image. Work on a bounded
    // lattice; revisit source pixels only inside small, plausible control footprints.
    private final int[] source, queue;
    private final byte[] grid;
    private final int stride, step, w, h;
    private VideoButton(int[] pixels, int width, int height) {
        source = pixels;
        stride = width;
        step = (Math.max(width,height)+767)/768;
        w = (width+step-1)/step;
        h = (height+step-1)/step;
        grid = new byte[w*h];
        queue = new int[w*h];
        for (int y=0, index=0; y<height; y+=step)
            for (int x=0; x<width; x+=step) grid[index++] = tone(pixels[y*width+x]);
    }

    // Gaps between hue ranges, low chroma, shadows and neutral surfaces abstain.
    // Keep these components to detect competing buttons in the same region.
    private static final String[] NAMES = {"","红色","橙色","黄色","绿色","蓝色","紫色","粉色","","","",""};
    private static byte tone(int p) {
        if ((p>>>24)!=255) return 0;
        int r=(p>>16)&255, g=(p>>8)&255, b=p&255;
        int max=Math.max(r,Math.max(g,b)), delta=max-Math.min(r,Math.min(g,b));
        if (max<96) return 8;
        if (delta<58 || delta*2<max) return max>194 ? (byte)9 : 10;
        int hue = max==r ? (g-b)*60/delta : max==g ? 120+(b-r)*60/delta : 240+(r-g)*60/delta;
        if (hue<0) hue+=360;
        if (hue<=10 || hue>=350) return 1;
        if (hue>=18 && hue<=38) return 2;
        if (hue>=48 && hue<=65) return 3;
        if (hue>=86 && hue<=152) return 4;
        if (hue>=201 && hue<=248) return 5;
        if (hue>=262 && hue<=292) return 6;
        if (hue>=319 && hue<=337 && max>=190) return 7;
        return 11;
    }

    private boolean matches(String region, int x, int y) {
        float cx=x*.5f/w, cy=y*.5f/h;
        if (region.startsWith("中")) return Math.abs(cx-.5f)<.15f && Math.abs(cy-.5f)<.15f;
        if (region.contains("左") && cx>.35f || region.contains("右") && cx<.65f) return false;
        // Corner controls in a letterboxed player can sit in the outer two
        // fifths of the screen. Keep a dead zone around the horizontal midline.
        float limit = region.endsWith("角") ? .4f : .35f;
        if (region.contains("上") || region.contains("顶")) return cy<=limit;
        if (region.contains("下") || region.contains("底")) return cy>=1-limit;
        return true;
    }

    private int add(int i, byte tone, int count) {
        if (grid[i]==tone) {
            grid[i]=(byte)-tone;
            queue[count++]=i;
        }
        return count;
    }

    private Candidate find(String region) {
        Candidate found=null;
        int budget=w*h/3;
        for (int i=0; i<grid.length; i++) {
            byte tone=grid[i];
            if (tone<=0) continue;
            int count=add(i,tone,0), l=w, t=h, r=0, b=0;
            for (int k=0; k<count; k++) {
                int at=queue[k], x=at%w, y=at/w;
                l=Math.min(l,x); t=Math.min(t,y); r=Math.max(r,x); b=Math.max(b,y);
                if (x>0) count=add(at-1,tone,count);
                if (x<w-1) count=add(at+1,tone,count);
                if (y>0) count=add(at-w,tone,count);
                if (y<h-1) count=add(at+w,tone,count);
            }
            int dx=r-l+1, dy=b-t+1, area=dx*dy;
            if (dx<16 || dy<12 || dx*5<dy*4 || dx>dy*6 || dx>w*.55 || dy>h*.35
                    || l<1 || t<1 || r+1>=w || b+1>=h || count<area*.55 || count>area*.985
                    || !matches(region,l+r,t+b)) continue;
            budget-=area;
            if (budget<0) return null;
            if (!button(l,t,dx,dy,tone,count)) continue;
            if (found!=null || NAMES[tone].isEmpty()) return null;
            found=new Candidate(tone,l*step,t*step,dx*step,dy*step);
        }
        return found;
    }

    private int pixel(int i) { return source[(i/w*stride + i%w)*step]; }
    private static int distance(int a, int b) {
        return Math.max(Math.abs((a&255)-(b&255)), Math.max(Math.abs((a>>8&255)-(b>>8&255)),
                Math.abs((a>>16&255)-(b>>16&255))));
    }

    // Each side must present a strong external edge and an unbroken band of fill.
    private boolean edge(int start, int along, int inward, int length, int depth, int fill) {
        int good=0,total=0;
        for (int n=length/4; n<length-length/4; n++) {
            int p=start+n*along;
            for (int d=0; d<=depth/9; d++,p+=inward) {
                if (distance(pixel(p),fill)>40) continue;
                int outside=p-inward;
                // Allow a single antialiased pixel between a flat face and its outline.
                int far=outside-inward;
                if (grid[outside]!=0 && distance(pixel(p+inward),fill)<=40
                        && (distance(pixel(outside),fill)>=84 || (far>=0 && far<grid.length
                        && (Math.abs(inward)!=1 || far/w==p/w) && grid[far]!=0
                        && distance(pixel(far),fill)>=105))) good++;
                break;
            }
            total++;
        }
        return good*5>=total*4;
    }

    // A bevel can change brightness yet keep the same hue. A circular control
    // must instead have a continuous coloured rim, a contrasting outside and
    // no filled corners. The independent glyph test below is still required.
    private boolean circle(int at, int dx, int dy, int tone, int fill) {
        if (Math.min(dx,dy)<24 || Math.abs(dx-dy) > Math.max(dx,dy)*.1) return false;
        int rim=0, tint=0, outer=0, clear=0;
        for (int j=0;j<dy;j++) for (int i=0;i<dx;i++) {
            float u=(2*i+1f)/dx-1, v=(2*j+1f)/dy-1;
            float rr=u*u+v*v;
            int pos=at+j*w+i;
            if (rr>.68f && rr<.85f) {
                rim++;
                if (Math.abs(grid[pos])==tone) tint++;
            } else if (rr>1.14f) {
                outer++;
                if (grid[pos]!=0 && Math.abs(grid[pos])!=tone && distance(pixel(pos),fill)>80) clear++;
            }
        }
        return tint>=rim*.86 && clear>=outer*.90;
    }

    private boolean button(int x, int y, int dx, int dy, int tone, int count) {
        int red=0,green=0,blue=0;
        for (int i=0; i<count; i++) {
            int p=pixel(queue[i]);
            red+=p>>16&255;
            green+=p>>8&255;
            blue+=p&255;
        }
        int fill=0xff000000 | red/count<<16 | green/count<<8 | blue/count;
        int stable=0;
        for (int i=0; i<count; i++) if (distance(pixel(queue[i]),fill)<=35) stable++;
        if (tone(fill)!=tone) return false;
        int at=y*w+x;
        boolean round = circle(at,dx,dy,tone,fill);
        if (!round && (stable<count*.88 || !edge(at,1,w,dx,dy,fill) || !edge(at+(dy-1)*w,1,-w,dx,dy,fill)
                || !edge(at,w,1,dy,dx,fill) || !edge(at+dx-1,w,-1,dy,dx,fill))) return false;
        // Require a centred, contrasting glyph with negative space. A solid colour patch,
        // a white rectangle or a highlight on a natural object is insufficient.
        int l=dx,r=0,t=dy,b=0, light=0,dark=0,other=0;
        for (int j=dy/7; j<dy-dy/7; j++) for (int i=dx/9; i<dx-dx/9; i++) {
            float u=(2*i+1f)/dx-1, v=(2*j+1f)/dy-1;
            if (u*u+v*v>.8f) continue;
            int pos=at+j*w+i;
            if (Math.abs(grid[pos])==tone) continue;
            int p=pixel(pos);
            if ((p>>>24)!=255) return false;
            if (distance(p,fill)<95) continue;
            // Soft text edges may retain a small tint from the control underneath.
            if (distance(p,0xffffff)<72) light++;
            else if (distance(p,0)<62) dark++;
            else { other++; continue; }
            l=Math.min(l,i); r=Math.max(r,i); t=Math.min(t,j); b=Math.max(b,j);
        }
        int ink=light+dark, area=dx*dy;
        return ink>=8 && ink>=area*.018 && ink<=area*.31 && other<=ink*(round ? .35 : .25)
                && Math.min(light,dark)<=ink*.06 && Math.abs(l+r+1-dx)<=dx*.25
                && Math.abs(t+b+1-dy)<=dy*.25 && r-l+1>=dx*.12 && b-t+1>=dy*.2
                && ink<(r-l+1)*(b-t+1)*.9;
    }
}
