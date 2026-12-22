package com.keepwork.mobile;

import java.awt.Color;
import java.awt.Font;
import java.awt.Graphics2D;
import java.awt.RenderingHints;
import java.awt.image.BufferedImage;
import java.util.Arrays;

/** JVM-only synthetic buttons. No device access, saved frames, or baked-in artwork. */
public final class VideoLabelTest {
    private static Graphics2D graphics(BufferedImage image, int background, int ink, String family, int style, int size) {
        Graphics2D g = image.createGraphics();
        g.setRenderingHint(RenderingHints.KEY_TEXT_ANTIALIASING,RenderingHints.VALUE_TEXT_ANTIALIAS_ON);
        g.setColor(new Color(background));
        g.fillRect(0,0,image.getWidth(),image.getHeight());
        g.setColor(new Color(ink));
        g.setFont(new Font(family,style,size));
        return g;
    }

    private static void template(char letter, int style, int[] out) {
        BufferedImage image = new BufferedImage(64,64,BufferedImage.TYPE_INT_RGB);
        Graphics2D g = graphics(image,0,0xffffff,"SansSerif",style == 0 ? Font.PLAIN : Font.BOLD,48);
        try { g.drawString(String.valueOf(letter),8,52); }
        finally { g.dispose(); }
        image.getRGB(0,0,64,64,out,0,64);
    }

    private static String scan(String label, int background, int ink, String family, int style, int size, int gap) {
        int w = (int)(size*(label.length()+1.5)), h = size*2;
        BufferedImage image = new BufferedImage(w+10,h+14,BufferedImage.TYPE_INT_RGB);
        Graphics2D g = graphics(image,background,ink,family,style,size);
        try {
            int width = g.getFontMetrics().stringWidth(label) + Math.max(0,label.length()-1)*gap;
            int x = 5+(w-width)/2;
            for (int i = 0; i < label.length(); i++) {
                char c = label.charAt(i);
                g.drawString(String.valueOf(c),x,7+h/2+size*3/8);
                x += g.getFontMetrics().charWidth(c)+gap;
            }
        } finally { g.dispose(); }
        int[] source = image.getRGB(0,0,w+10,h+14,null,0,w+10);
        int[] copy = source.clone();
        String result = VideoLabel.read(source,w+10,5,7,w,h,VideoLabelTest::template);
        if (!Arrays.equals(copy,source)) throw new AssertionError("modified image");
        return result;
    }

    // Use the same words on circles with dark outer rims, with a font
    // slant, and with a two-sided shadow. Also vary the kerning and scale.
    private static String control(String text, int size, int effect, int gap) {
        boolean circle = effect < 2;
        int w = size*(circle ? 4 : 6), h = size*(circle ? 4 : 2);
        BufferedImage image = new BufferedImage(w,h,BufferedImage.TYPE_INT_RGB);
        Graphics2D g = graphics(image,0,0xffffff,"SansSerif",Font.BOLD,size);
        try {
            g.setRenderingHint(RenderingHints.KEY_ANTIALIASING,RenderingHints.VALUE_ANTIALIAS_ON);
            g.setColor(new Color(0x386dda));
            if (circle) g.fillOval(w/14,h/14,w-2*(w/14),h-2*(h/14));
            else g.fillRect(0,0,w,h);
            if (effect == 2) {
                g.translate(0,h/2);
                g.shear(-.22,0);
                g.translate(0,-h/2);
            }
            int width = g.getFontMetrics().stringWidth(text)+(text.length()-1)*gap;
            int x = (w-width)/2, y = h/2+size*3/8;
            for (int i = 0; i < text.length(); i++) {
                String c = text.substring(i,i+1);
                if (effect == 3) {
                    g.setColor(Color.BLACK);
                    g.drawString(c,x-1,y-1);
                    g.drawString(c,x+1,y+1);
                }
                g.setColor(effect == 1 ? Color.BLACK : Color.WHITE);
                g.drawString(c,x,y);
                x += g.getFontMetrics().stringWidth(c)+gap;
            }
        } finally { g.dispose(); }
        return VideoLabel.read(image.getRGB(0,0,w,h,null,0,w),w,0,0,w,h,VideoLabelTest::template);
    }

    private static void variants() {
        int total = 0, accepted = 0, rejected = 0;
        for (int effect = 0; effect < 4; effect++) {
            int before = accepted;
            for (int size : new int[]{14,18,19,22,28,32}) for (int gap : new int[]{0,1}) {
                for (String word : new String[]{"GO","OK","LIVE","PLAY","STOP","HOME","MUTE","NEXT"}) {
                    for (String suffix : new String[]{"","!"}) {
                        String result = control(word+suffix,size,effect,gap);
                        if (!result.isEmpty() && !result.equals(word)) throw new AssertionError(word+" -> "+result);
                        if (result.equals(word)) accepted++;
                        total++;
                    }
                }
                for (String other : new String[]{"5TOP","ST0P","G0","G0!","6O","GQ","GO1","0K",
                        "H0ME","G O","GO!!","GO?","G!O","60","90","S7OP","0O"}) {
                    String result = control(other,size,effect,gap);
                    if (!result.isEmpty()) throw new AssertionError(other+" -> "+result);
                    rejected++;
                }
            }
            if (before == accepted) throw new AssertionError("all variants missed "+effect);
        }
        System.out.println("VideoLabel effects "+accepted+"/"+total+", rejected "+rejected+" distractors");
    }

    public static void main(String[] args) {
        int[] flat = new int[94*94];
        Arrays.fill(flat,0xff426aaa);
        java.util.List<VideoLabel.Miss> misses = new java.util.ArrayList<>();
        if (!VideoLabel.read(flat,94,0,0,94,94,VideoLabelTest::template,misses::add).isEmpty()
                || !misses.equals(java.util.List.of(VideoLabel.Miss.MASK))) throw new AssertionError("Empty mask");
        for (int y=40; y<45; y++) Arrays.fill(flat,y*94+26,y*94+68,0xffffffff);
        misses.clear();
        if (!VideoLabel.read(flat,94,0,0,94,94,VideoLabelTest::template,misses::add).isEmpty()
                || !misses.equals(java.util.List.of(VideoLabel.Miss.BOUNDS))) throw new AssertionError("Thin rule");
        variants();
        String[] words = {"GO", "OK", "STOP", "NEXT", "PAUSE", "PLAY", "HOME", "LIVE", "BACK", "MUTE", "START", "MENU"};
        int seen = 0, total = 0, decorated = 0, negative = 0;
        for (int size : new int[]{14,18,19,24,32,40,48}) {
            for (int style : new int[]{Font.PLAIN,Font.BOLD}) for (int ink : new int[]{0,0xffffff}) {
                for (String word : words) {
                    String result = scan(word,0x8875dd,ink,"SansSerif",style,size,2);
                    total++;
                    if (!result.isEmpty()) {
                        if (!result.equals(word)) throw new AssertionError(word+" -> "+result);
                        seen++;
                    }
                    String marked = scan(word+"!",0xdf7010,ink,"SansSerif",style,size,2);
                    if (!marked.isEmpty()) {
                        if (!marked.equals(word)) throw new AssertionError(word+"! -> "+marked);
                        decorated++;
                    }
                }
                for (String label : new String[]{"", "NO", "ST0P", "G0", "CO", "GC", "GOO", "STOPS",
                        "GO?", "STQP", "S7OP", "60", "OD", "0K", "G", "STOP12", "PAY", "OFF", "AB",
                        "BACKUP", "CTOP", "SIOP", "5TOP", "GQ", "GG", "GO1", "G!O", "G O", "PLAY2",
                        "1GO", "XGO", "SPOP", "G.O", "0O", "90", "GK", "GO!!"}) {
                    String wrong = scan(label,0x2888d9,ink,"SansSerif",style,size,2);
                    negative++;
                    if (!wrong.isEmpty()) throw new AssertionError(label+" -> "+wrong);
                }
            }
        }
        // Every word on the same background, then change the background only.
        for (int background : new int[]{0xeb3275,0x75eb32,0x3275eb}) {
            int clear = 0;
            for (String word : words) {
                String result = scan(word,background,0xffffff,"SansSerif",Font.BOLD,48,2);
                if (!result.isEmpty() && !result.equals(word)) throw new AssertionError(word+" -> "+result);
                if (word.equals(result)) clear++;
            }
            if (clear < words.length*2/3) throw new AssertionError("missed high-contrast controls");
        }
        if (seen < total/3 || decorated < total/10) throw new AssertionError("too many clear controls missed");
        if (!scan("GO",0xd32610,0xdc2918,"SansSerif",Font.BOLD,48,2).isEmpty()
                || !scan("STOP",0x437826,0xffffff,"SansSerif",Font.BOLD,8,2).isEmpty()
                || !scan("PLAY",0x2050aa,0xffffff,"SansSerif",Font.BOLD,40,-12).isEmpty())
            throw new AssertionError("accepted weak, tiny or overlapping ink");
        int[] blank = new int[64*64];
        Arrays.fill(blank,0xff366ad8);
        if (!VideoLabel.read(blank,64,0,0,64,64,VideoLabelTest::template).isEmpty()
                || !VideoLabel.read(blank,64,Integer.MAX_VALUE,0,64,64,VideoLabelTest::template).isEmpty()
                || !VideoLabel.read(blank,64,0,1,64,64,VideoLabelTest::template).isEmpty()
                || !VideoLabel.read(blank,0,0,0,64,64,VideoLabelTest::template).isEmpty())
            throw new AssertionError("blank or invalid input");
        System.out.println("VideoLabel controls "+seen+"/"+total+", decorated "+decorated+"/"+total
                +", rejected "+negative+" non-labels");
    }
}
