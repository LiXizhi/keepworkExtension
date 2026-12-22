package com.keepwork.mobile;

import java.util.Arrays;

/** Synthetic images only. All colours, regions, lettering and bars are generated locally. */
public final class VideoButtonTest {
    private static final String TOP = "请重新看手机屏幕，视频右上角的按钮是什么颜色？";
    private static final String CENTER = "当前帧中央的按钮是什么颜色";
    private static final String LABEL = "请看手机屏幕，视频右上角按钮上的英文是什么？";
    private final int w, h;
    private final int[] pixels;

    private VideoButtonTest(int width, int height) {
        w=width; h=height;
        pixels=new int[w*h];
        Arrays.fill(pixels,0xff505050);
    }

    private void draw(int x, int y, int width, int height, int color, int glyph) {
        for (int j=0;j<height;j++) for (int i=0;i<width;i++) {
            double a=(double)i/width, b=(double)j/height;
            int p=color;
            if (glyph==1 && a>=.35 && a<.68 && Math.abs(b-.5)<(.68-a)*.65) p=0xffffffff;
            if (glyph==2 && (Math.abs(a-.4)<.045 || Math.abs(a-.6)<.045) && Math.abs(b-.5)<.24) p=0xff101010;
            if (glyph==3 && Math.abs(a-.5)<.17 && Math.abs(b-.5)<.19) p=0xffffffff;
            if (glyph==4 && (Math.pow(a-.5,2)+Math.pow(b-.5,2)>.24)) continue;
            if (glyph==5 && Math.abs(b-.5)<.23 && (Math.abs(a-.32)<.03 || Math.abs(a-.48)<.03
                    || Math.abs(a-.65)<.03 || a>=.32 && a<=.48 && Math.abs(b-.5)<.05)) p=0xffffffff;
            pixels[(y+j)*w+x+i]=p;
        }
    }

    private void expect(String question, String expected) {
        int[] before=pixels.clone();
        String actual=VideoButton.color(question,pixels,w,h);
        if (!actual.equals(expected) || !Arrays.equals(before,pixels))
            throw new AssertionError(question+" expected "+expected+" got "+actual);
    }

    private void expectCrop(String question, int x, int y, int width, int height) {
        int[] before=pixels.clone();
        int[] crop=VideoButton.labelCrop(question,pixels,w,h);
        if (!VideoButton.labelEligible(question) || VideoButton.eligible(question)
                || !VideoButton.color(question,pixels,w,h).isEmpty() || !Arrays.equals(before,pixels)
                || crop==null || crop.length!=4) throw new AssertionError(question);
        int left=crop[0], top=crop[1], right=left+crop[2], bottom=top+crop[3];
        // Preserve the whole original control and some context, even with non-unit sampling.
        if (left<0 || top<0 || right>w || bottom>h || left>Math.max(0,x-4) || top>Math.max(0,y-4)
                || right<Math.min(w,x+width+4) || bottom<Math.min(h,y+height+4)
                || crop[2]>width+2*height || crop[3]>3*height)
            throw new AssertionError(question+" bad crop "+Arrays.toString(crop));
    }

    private void noCrop(String question) {
        if (VideoButton.labelCrop(question,pixels,w,h)!=null) throw new AssertionError(question);
    }

    // Rounded control, outline, soft edges and a mild gradient. Vary sub-block noise
    // and the phase of the control relative to the scan lattice, as in moving video.
    private void rounded(int x, int y, int dx, int dy, int phase) {
        int radius=dy/3;
        for (int j=0;j<dy;j++) for (int i=0;i<dx;i++) {
            int outsideX=Math.max(0,Math.max(radius-i,i-dx+1+radius));
            int outsideY=Math.max(0,Math.max(radius-j,j-dy+1+radius));
            double edge=radius-Math.hypot(outsideX,outsideY);
            if (edge<0) continue;
            int noise=(i*11+j*7+phase*3)%13-6 + ((i/8+j/8+phase)%5-2)*2;
            int gradient=32*j/dy-16;
            int p=0xff3875d5 + 0x010101*(gradient+noise);
            if (edge<3) p=0xffeeeeee;
            else if (edge<4) p=0xff8da5e5;
            else {
                int sx=Math.abs(i-dx/2), sy=Math.abs(j-dy/2);
                int d=Math.max(Math.abs(sx-dx/10)-dx/24,sy-dy/4);
                if (d<0) p=0xfff8f8f8+noise/2*0x010101;
                else if (d==0) p=0xffbed2ea;
            }
            pixels[(y+j)*w+x+i]=p;
        }
    }

    public static void main(String[] args) {
        VideoButtonTest wide=new VideoButtonTest(640,360);
        wide.draw(468,42,120,52,0xff286aec,1);
        wide.draw(40,245,105,55,0xffffaa1b,2);
        wide.expect(TOP,"蓝色");
        for (String q : new String[]{"那视频里右上角的按钮是什么颜色的？",
                "再问一下，这一帧右上角那个按键什么颜色呀",
                "那么这段视频画面里面右上角的按钮现在是啥颜色呢"}) {
            if (!ScreenQuestion.complete(q) || !VideoButton.eligible(q)
                    || !VideoQuestion.answer(q,"蓝色").equals("蓝色。")) throw new AssertionError(q);
            wide.expect(q,"蓝色");
        }
        for (String q : new String[]{"那视频里右上角的按键是什么颜色的，点击一下",
                "如果视频里右上角的按钮是什么颜色的","再问一下视频里右上角的按键是什么颜色的，取消",
                "那视频里右上角的按键是什么颜色的验证码","那右上角的按键是什么颜色的",
                "那视频里右上角的按键是什么颜","再问一下这一帧右上角的按钮现在是"}) {
            if (VideoButton.eligible(q) || VideoQuestion.complete(q)) throw new AssertionError(q);
        }
        for (String q : new String[]{"右上角的按钮是什么颜色？","那右上角这个按钮是什么颜色",
                "请问屏幕右上角的按钮颜色是什么","现在右上角的按钮是啥颜色呀"}) {
            if (VideoButton.eligible(q) || VideoQuestion.complete(q) || ScreenQuestion.direct(q)
                    || !"蓝色".equals(VideoButton.screenColor(q,wide.pixels,wide.w,wide.h)))
                throw new AssertionError(q);
        }
        for (String q : new String[]{TOP,null,"","不要看右上角按钮是什么颜色","上面是什么颜色",
                "如果右上角按钮是啥颜色","点右上角按钮是什么颜色","右上角按钮的字是什么颜色",
                "右上角按钮是什么颜色，点击它","右上角按钮是什么颜色或者数字","按钮是什么颜色",
                "左下角和右上角按钮什么颜色","右上角按钮是什么颜","右上角按钮的颜色"}) {
            if (!VideoButton.screenRegion(q).isEmpty()) throw new AssertionError(q);
        }
        wide.expect("视频左下角按钮的颜色是什么","橙色");
        wide.expect("视频左上角的按钮是什么颜色","");
        wide.expect(CENTER,"");
        wide.expectCrop(LABEL,468,42,120,52);
        wide.expectCrop("视频右上角的按钮上写着什么英文？",468,42,120,52);
        wide.expectCrop("视频右上角按钮上是什么英文字母？",468,42,120,52);
        wide.expectCrop("请看手机屏幕，视频右上角按钮上的英语是什么？",468,42,120,52);
        wide.expectCrop("视频左下角的按钮上英文单词是什么",40,245,105,55);
        wide.noCrop("视频左上角的按钮上的英文是什么");
        for (String q : new String[]{null,"",TOP,"视频按钮上的英文是什么","视频右上角的英文是什么",
                "别看视频右上角按钮上的英文是什么","视频右上角按钮上的英文是",
                "视频右上角按钮旁边的英文是什么","视频右上角按钮上的英文是什么，点击一下",
                "视频小窗右上角按钮上的英文是什么","视频左下角和右上角按钮上的英文是什么",
                "视频右上角的按钮上的文字是什么","屏幕右上角按钮上的英文是什么"}) {
            if (VideoButton.labelEligible(q)) throw new AssertionError(q);
            wide.noCrop(q);
        }
        for (String q : new String[]{null,"","视频按钮什么颜色","屏幕右上角的按钮是什么颜色",
                "视频右上角的按钮上的图标是什么颜色","视频右上角按钮旁边人物的衣服是什么颜色",
                "视频小窗口右上角的按钮是什么颜色","视频右上角的播放按钮是什么颜色",
                "视频右上角图标是什么颜色","别看视频右上角的按钮是什么颜色",
                "视频右上角的按钮是什么颜色，点击一下","视频右上角的按钮是什么颜",
                "视频右上角按钮和左下角按钮的颜色是什么","如果视频右上角按钮是什么颜色"}) wide.expect(q,"");
        wide.draw(465,100,113,50,0xffe94831,1);
        if (!VideoButton.screenColor("右上角按钮是什么颜色",wide.pixels,wide.w,wide.h).isEmpty())
            throw new AssertionError("Ambiguous full-screen control");
        wide.expect(TOP,"");
        wide.noCrop(LABEL);
        wide.draw(465,100,113,50,0xff286aec,5);
        wide.noCrop(LABEL);

        VideoButtonTest corner=new VideoButtonTest(641,365);
        corner.draw(523,2,116,52,0xff286aec,5);
        corner.expectCrop("读出视频右上角的按钮上的英文",523,2,116,52);
        corner.draw(523,2,116,52,0xff286aec,0);
        corner.noCrop(LABEL);

        VideoButtonTest tall=new VideoButtonTest(1080,1920);
        tall.draw(805,294,186,90,0xff28ba53,1);
        tall.expect(TOP,"绿色");
        tall.expectCrop(LABEL,805,294,186,90);
        for (int phase=0;phase<6;phase++) {
            VideoButtonTest motion=new VideoButtonTest(1280,720);
            motion.rounded(960+phase,56+phase,196,92,phase);
            motion.expect(TOP,"蓝色");
            motion.expectCrop(LABEL,960+phase,56+phase,196,92);
        }
        // Shaded circular control: both sides of the bevel have the same hue.
        for (boolean glyph : new boolean[]{true,false}) {
            VideoButtonTest bevel = new VideoButtonTest(384,640);
            for (int j=-30;j<=30;j++) for (int i=-30;i<=30;i++) {
                if (j*j+i*i > 30*30) continue;
                int c = i+j<0 ? 0xff8840a8 : 0xffd572ff;
                if (glyph && Math.abs(Math.abs(i)-6)<3 && Math.abs(j)<12) c=0xff101010;
                bevel.pixels[(j+510)*384+64+i] = c;
            }
            bevel.expect("视频左下角按钮是什么颜色？",glyph ? "紫色" : "");
            String label="视频左下角的按钮上的英文是什么？";
            if (glyph) bevel.expectCrop(label,34,480,61,61);
            else bevel.noCrop(label);
        }
        VideoButtonTest middle=new VideoButtonTest(320,640);
        middle.draw(105,295,110,50,0xffe8272a,1);
        middle.expect(CENTER,"红色");
        for (int glyph : new int[]{0,3,4}) {
            middle.draw(105,295,110,50,0xff505050,0);
            middle.draw(105,295,110,50,0xffe8272a,glyph);
            middle.expect(CENTER,"");
        }
        for (int c : new int[]{0xff666666,0xff141414,0xff00ffff,0x00ff0000}) {
            middle.draw(105,295,110,50,c,1);
            middle.expect(CENTER,"");
            middle.noCrop("当前帧中央按钮上的英文是什么");
        }
        Arrays.fill(middle.pixels,0xff000000);
        middle.expect(CENTER,"");
        if (!VideoButton.color(CENTER,null,100,100).isEmpty()
                || !VideoButton.color(TOP,new int[2],640,360).isEmpty()) throw new AssertionError();
        if (VideoButton.labelCrop(LABEL,null,100,100)!=null
                || VideoButton.labelCrop(LABEL,new int[2],640,360)!=null) throw new AssertionError();
        System.out.println("PASS single-region video button fill colours, label crops and abstentions");
    }
}
