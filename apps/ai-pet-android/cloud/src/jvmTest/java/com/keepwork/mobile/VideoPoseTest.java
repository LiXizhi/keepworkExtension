package com.keepwork.mobile;

import java.awt.*;
import java.awt.geom.*;
import java.awt.image.BufferedImage;
import java.awt.image.DataBufferInt;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.Map;

/** In-memory Java2D fixtures. Run headless with VideoPose on the same classpath.
 * --verbose prints the parameters of every wrong result or abstention.
 * Reject false positives, incorrect orientation and lost pose coverage.
 */
public final class VideoPoseTest {
    private static final String STAND = "站着", LEFT = "上身向画面左侧倾斜",
            RIGHT = "上身向画面右侧倾斜", FLAT = "上身接近水平";
    private static final Color INK = new Color(0x101017);
    private static final int[][] COLORS = {
            {0x122445, 0x304471, 0xbcbec4}, {0x254533, 0x141b27, 0xf2f2ee},
            {0x5c516c, 0x2c243b, 0xdbd9d6}
    };
    private static final int[] ANGLES = {0, -3, 3, -35, 35, -54, 54, -86, 86, -90, 90};

    private record View(int w, int h, int x, int y, double scale) {}
    private static final View[] VIEWS = {
            new View(320, 220, 0, 0, .38), new View(455, 312, 11, 27, .66),
            new View(591, 469, 0, 79, .99), new View(839, 480, 51, 9, 1.36)
    };
    private static final String[] NEGATIVES = {"blank", "text", "play", "two", "head", "cropped-second",
            "second-head", "second-boot",
            "geometry", "occluded", "no-head", "rim", "head-and-dot", "pause"};
    private static final Map<String, Counts> STATS = new LinkedHashMap<>();
    private static final class Counts {
        int right, wrong, missed;
    }
    private static boolean verbose;

    private static void paint(Graphics2D g, Shape shape, Color color, float width) {
        g.setColor(color);
        g.fill(shape);
        g.setColor(INK);
        g.setStroke(new BasicStroke(width, BasicStroke.CAP_ROUND, BasicStroke.JOIN_ROUND));
        g.draw(shape);
    }

    // The hip is (0,0). The head travels with the torso while the leg remains vertical.
    // Mirror the foot, face and arm independently of the screen-space lean.
    private static void figure(Graphics2D scene, double x, double y, double scale, int angle,
                               int face, Color fill, String mode) {
        Graphics2D g = (Graphics2D) scene.create();
        try {
            g.translate(x, y);
            g.scale(scale * face, scale);
            if (!mode.equals("head") && !mode.equals("head-and-dot")) {
                Path2D leg = new Path2D.Double();
                leg.moveTo(-11, -4);
                leg.lineTo(12, -4);
                leg.lineTo(12, 74);
                leg.curveTo(31, 72, 35, 85, 34, 95);
                leg.quadTo(33, 101, 20, 101);
                leg.lineTo(-5, 101);
                leg.quadTo(-13, 100, -12, 91);
                leg.closePath();
                paint(g, leg, fill, 4);
                g.rotate(Math.toRadians(face * angle));
                paint(g, new RoundRectangle2D.Double(-16, -95, 33, 101, 16, 24), fill, 4);
                Path2D arm = new Path2D.Double();
                arm.moveTo(-7, -77);
                arm.quadTo(0, -81, 4, -72);
                arm.lineTo(17, -24);
                arm.quadTo(32, -2, 14, 2);
                arm.quadTo(1, 3, 4, -16);
                arm.lineTo(-9, -66);
                arm.closePath();
                paint(g, arm, fill, 3.5f);
            }
            if (mode.equals("no-head")) return;
            paint(g, new Ellipse2D.Double(-24, -153, 48, 48), fill, 4);
            g.setColor(INK);
            g.fill(new Ellipse2D.Double(0, -140, 7, 13));
            g.fill(new Ellipse2D.Double(11, -138, 6, 11));
            g.setStroke(new BasicStroke(3));
            g.draw(new Arc2D.Double(1, -126, 15, 8, 200, 130, Arc2D.OPEN));
            if (mode.equals("head-and-dot")) paint(g, new Ellipse2D.Double(-15,-81,30,30),fill,4);
        } finally {
            g.dispose();
        }
    }

    private static void negative(Graphics2D g, View v, String kind, int face, Color fill) {
        double x = v.w * .5, y = v.h * .62, s = v.scale;
        switch (kind) {
            case "blank" -> {}
            case "text" -> {
                g.setColor(fill);
                g.setFont(new Font(Font.SANS_SERIF, Font.BOLD, v.h / 6));
                g.drawString("GO!  100", v.w/8, v.h/2);
                g.drawString("11 : 00", v.w/5, 3*v.h/4);
            }
            case "play", "pause" -> {
                g.translate(x, y);
                g.scale(s * face, s);
                paint(g, new Ellipse2D.Double(-65, -65, 130, 130), fill, 4);
                g.setColor(INK);
                if (kind.equals("play")) g.fillPolygon(new int[]{-20,-20,35}, new int[]{-37,37,0}, 3);
                else { g.fillRect(-25,-30,16,60); g.fillRect(9,-30,16,60); }
            }
            case "two" -> {
                figure(g, x*.57, y, s, -39, face, fill, kind);
                figure(g, x*1.43, y, s, 39, -face, fill, kind);
            }
            case "cropped-second", "second-head", "second-boot" -> {
                figure(g, x*.57, y, s, 0, face, fill, kind);
                double secondX = kind.equals("cropped-second") ? v.w : x*1.48;
                double secondY = kind.equals("second-head") ? 128*s :
                        kind.equals("second-boot") ? v.h-89*s : y;
                figure(g, secondX, secondY, s, 0, -face, fill, kind);
            }
            case "geometry" -> {
                g.translate(x, y);
                g.scale(s * face, s);
                paint(g, new Ellipse2D.Double(-26,-155,52,52),fill,4);
                paint(g, new Rectangle2D.Double(-18,-90,36,86),fill,4);
                paint(g, new Rectangle2D.Double(-12,2,24,94),fill,4);
            }
            case "occluded" -> {
                figure(g, x, y, s, 35 * face, face, fill, kind);
                g.setColor(INK);
                g.fill(new Rectangle2D.Double(0, y - 69*s, v.w, 124*s));
            }
            case "rim" -> figure(g, face == 1 ? 0 : v.w, y, s, 0, face, fill, kind);
            case "head", "head-and-dot", "no-head" -> figure(g, x, y, s, 0, face, fill, kind);
            default -> throw new AssertionError(kind);
        }
    }

    private static void run(View v) {
        int stride = v.w + 2*v.x;
        BufferedImage image = new BufferedImage(stride, v.h + 2*v.y, BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        int[] before = new int[pixels.length];
        for (int palette = 0; palette < COLORS.length; palette++) {
            int[] rgb = COLORS[palette];
            Color fill = new Color(rgb[2]);
            for (int face : new int[]{-1, 1}) {
                for (int test = 0; test < 3*ANGLES.length + NEGATIVES.length; test++) {
                    boolean positive = test < 3*ANGLES.length;
                    int angle = ANGLES[test % ANGLES.length];
                    String expected = !positive ? "" : Math.abs(angle) < 5 ? STAND :
                            Math.abs(angle) > 80 ? FLAT : angle < 0 ? LEFT : RIGHT;
                    String kind = positive ? expected : NEGATIVES[test - 3*ANGLES.length];
                    Graphics2D g = image.createGraphics();
                    try {
                        g.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
                        g.setRenderingHint(RenderingHints.KEY_STROKE_CONTROL, RenderingHints.VALUE_STROKE_PURE);
                        g.setColor(Color.BLACK);
                        g.fillRect(0, 0, stride, image.getHeight());
                        g.translate(v.x, v.y);
                        g.setClip(0, 0, v.w, v.h);
                        g.setPaint(new GradientPaint(0, 0, new Color(rgb[0]), v.w, v.h, new Color(rgb[1])));
                        g.fillRect(0, 0, v.w, v.h);
                        if (positive) {
                            int pos = test / ANGLES.length;
                            double margin = 161 * v.scale;
                            double x = margin + pos * (v.w - 2*margin) / 2;
                            double y = (.56 + .05*pos) * v.h;
                            figure(g, x, y, v.scale, angle, face, fill, "single");
                        } else negative(g, v, kind, face, fill);
                    } finally {
                        g.dispose();
                    }
                    System.arraycopy(pixels, 0, before, 0, pixels.length);
                    String got = VideoPose.read(pixels, stride, v.x, v.y, v.w, v.h);
                    if (!positive && (VideoPose.hasSubject(pixels,stride,v.x,v.y,v.w,v.h,-1)
                            || VideoPose.hasSubject(pixels,stride,v.x,v.y,v.w,v.h,1)))
                        throw new AssertionError("False regional subject: " + kind);
                    if (!Arrays.equals(pixels, before)) throw new AssertionError("VideoPose changed input");
                    Counts c = STATS.computeIfAbsent(kind, key -> new Counts());
                    if (expected.equals(got)) c.right++;
                    else {
                        if ("".equals(got)) c.missed++;
                        else c.wrong++;
                        if (verbose) System.out.printf("%s view=%d palette=%d face=%d pos=%d angle=%d got='%s'%n",
                                kind, v.w, palette, face, positive ? test / ANGLES.length : -1,
                                positive ? angle : 0, got);
                    }
                }
            }
        }
    }

    private static void playerControls() {
        int w = 480, h = 320;
        BufferedImage image = new BufferedImage(w, h, BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        for (int people = 0; people <= 3; people++) {
            Graphics2D g = image.createGraphics();
            try {
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
                g.setColor(new Color(0x152342));
                g.fillRect(0,0,w,h);
                g.setColor(Color.WHITE);
                g.fillRect(0,270,w,3);
                g.fillOval(115,265,13,13);
                g.fillPolygon(new int[]{18,18,36}, new int[]{286,306,296}, 3);
                if (people > 0) figure(g,175,148,.85,-90,1,Color.LIGHT_GRAY,"single");
                if (people == 2) figure(g,355,148,.85,0,1,Color.LIGHT_GRAY,"single");
                if (people == 3) figure(g,330,348,.40,0,1,Color.LIGHT_GRAY,"head");
            } finally { g.dispose(); }
            String pose = VideoPose.read(pixels,w,0,0,w,h);
            if (!(people == 1 ? FLAT : "").equals(pose)) throw new AssertionError("Player controls: " + people);
        }
    }

    // One column of dark outline remains. A complete head here must also
    // count as a second person when another figure is visible.
    private static void thinRim() {
        int stride = 800, w = 480, h = 300;
        BufferedImage image = new BufferedImage(stride, h, BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        Graphics2D g = image.createGraphics();
        try {
            g.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
            g.setColor(new Color(0x152342));
            g.fillRect(0,0,stride,h);
            Color fill = new Color(0xc3c4c8);
            figure(g,230,162,.85,-45,1,fill,"single");
            int edge = stride;
            for (int i = 0; i < pixels.length; i++)
                if (((pixels[i] >>> 16) & 255) >= 106) edge = Math.min(edge, i % stride);
            if (!LEFT.equals(VideoPose.read(pixels,stride,edge-1,0,w,h)))
                throw new AssertionError("Complete head with a thin rim");
            if (!VideoPose.read(pixels,stride,edge+8,0,w,h).isEmpty())
                throw new AssertionError("Clipped head");
            figure(g,440,168,.85,0,1,fill,"single");
            if (!VideoPose.read(pixels,stride,edge-1,0,w,h).isEmpty())
                throw new AssertionError("Second person at the edge");
        } finally { g.dispose(); }
    }

    private static void overlayOrSecondHead() {
        int w = 480, h = 270;
        BufferedImage image = new BufferedImage(w, h, BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        StringBuilder failures = new StringBuilder();
        for (String test : new String[]{"plain", "play", "stick", "both", "caption",
                "second-center", "second-edge", "second-profile", "second-caption"}) {
            Graphics2D g = image.createGraphics();
            try {
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
                g.setRenderingHint(RenderingHints.KEY_STROKE_CONTROL, RenderingHints.VALUE_STROKE_PURE);
                g.setColor(new Color(0x203967));
                g.fillRect(0, 0, w, h);
                figure(g, 128, 150, .82, -45, 1, Color.LIGHT_GRAY, "single");
                if (test.equals("play") || test.equals("both") || test.equals("second-edge")) {
                    paint(g, new Ellipse2D.Double(216, 76, 48, 48), Color.WHITE, 2);
                    g.fillPolygon(new int[]{234, 234, 252}, new int[]{89, 111, 100}, 3);
                }
                if (test.equals("stick") || test.equals("both") || test.equals("second-center")) {
                    g.setColor(new Color(226, 234, 242, 151));
                    g.fillOval(423, 184, 64, 64);
                    g.setColor(new Color(242, 243, 245, 189));
                    g.setStroke(new BasicStroke(3));
                    g.drawOval(425, 186, 60, 60);
                    g.fillOval(441, 202, 28, 28);
                }
                if (test.endsWith("caption")) {
                    Font font = new Font(Font.SANS_SERIF, Font.BOLD, 18);
                    Shape line = font.createGlyphVector(g.getFontRenderContext(), "A TRAIN ON THE ROAD")
                            .getOutline(132, 260);
                    g.setStroke(new BasicStroke(3));
                    g.setColor(INK);
                    g.draw(line);
                    g.setColor(Color.WHITE);
                    g.fill(line);
                }
                switch (test) {
                    case "second-center" -> figure(g, 240, 229, 1, 0, 1, Color.WHITE, "head");
                    case "second-edge" -> figure(g, 470, 345, 1, 0, -1, Color.WHITE, "head");
                    // Eyes and mouth are outside the crop. The visible arc resembles the stick.
                    case "second-profile" -> figure(g, 480, 345, 1, 0, 1, Color.WHITE, "head");
                    case "second-caption" -> figure(g, 111, 316, .5, 0, 1, Color.WHITE, "head");
                }
            } finally { g.dispose(); }
            String got = VideoPose.read(pixels, w, 0, 0, w, h);
            boolean ok = test.startsWith("second-") ? got.isEmpty()
                    : LEFT.equals(got) || test.equals("caption") && got.isEmpty();
            if (!ok) failures.append(test).append("=[").append(got).append("] ");
        }
        if (failures.length() > 0) throw new AssertionError("Overlay detection " + failures);
    }

    private static void midFrameCaptions() {
        int w = 384, h = 216;
        BufferedImage image = new BufferedImage(w, h, BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        Font font = new Font(Font.SANS_SERIF, Font.BOLD, 19);
        StringBuilder failures = new StringBuilder();
        for (String text : new String[]{"", "OPEN ROAD", "白云穿过山谷间"}) {
            if (font.canDisplayUpTo(text) >= 0) continue;
            for (boolean bar : new boolean[]{false, true}) for (int hip : new int[]{0, 163, 184}) {
                if (!bar && hip == 184) continue;
                Graphics2D g = image.createGraphics();
                try {
                    g.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
                    g.setRenderingHint(RenderingHints.KEY_STROKE_CONTROL, RenderingHints.VALUE_STROKE_PURE);
                    g.setColor(new Color(0x182b4a));
                    g.fillRect(0, 0, w, h);
                    figure(g, 96, 119, .67, -45, 1, Color.LIGHT_GRAY, "single");
                    if (!text.isEmpty()) {
                        Shape line = new java.awt.font.TextLayout(text, font, g.getFontRenderContext())
                                .getOutline(AffineTransform.getTranslateInstance(152, 151));
                        g.setColor(INK);
                        g.setStroke(new BasicStroke(3));
                        g.draw(line);
                        g.setColor(Color.WHITE);
                        g.fill(line);
                    }
                    // The second face is only about twelve pixels across after antialiasing.
                    if (hip != 0) figure(g, 363, hip, .25, -45, 1, Color.LIGHT_GRAY, "single");
                    if (bar) {
                        g.setColor(Color.WHITE);
                        g.fillRect(0, 194, w, 3);
                        g.fillOval(104, 189, 13, 13);
                        g.fillPolygon(new int[]{12, 12, 24}, new int[]{201, 214, 208}, 3);
                    }
                } finally { g.dispose(); }
                String got = VideoPose.read(pixels, w, 0, 0, w, h);
                if (!(hip != 0 ? "" : LEFT).equals(got))
                    failures.append(" [").append(text).append(" bar=").append(bar)
                            .append(" secondHip=").append(hip).append(" got=").append(got).append("]");
            }
        }
        if (failures.length() != 0) throw new AssertionError("Mid-frame captions" + failures);
    }

    // Portrait playback with slightly uneven letterboxing. Each overlay must
    // leave a single figure readable and must not hide a second figure.
    private static void portraitPlayer(int w, int h) {
        int top = 21*h/100, bottom = 198*h/1000;
        BufferedImage image = new BufferedImage(w, h, BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        int pad = 1, caption = 2, track = 4, play = 8;
        for (int layers = 0; layers < 16; layers++) for (int people = 1; people <= 2; people++) {
            Graphics2D g = image.createGraphics();
            try {
                g.setColor(Color.BLACK);
                g.fillRect(0, 0, w, h);
                g.setColor(new Color(0x162949));
                g.fillRect(0, top, w, h-top-bottom);
                g.translate(0, top);
                g.scale(w/600., (h-top-bottom)/800.);
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
                g.setRenderingHint(RenderingHints.KEY_STROKE_CONTROL, RenderingHints.VALUE_STROKE_PURE);
                figure(g, 100, 600, .9, 0, 1, Color.LIGHT_GRAY, "single");
                if (people == 2) figure(g, 450, 590, .86, 0, -1, Color.LIGHT_GRAY, "single");
                if ((layers & pad) != 0) {
                    g.setColor(new Color(245, 245, 245, 156));
                    g.fillOval(500, 660, 70, 70);
                    g.setColor(new Color(0x0c101a));
                    g.fillRect(480, 700, 110, 72);
                }
                if ((layers & caption) != 0) {
                    Font font = new Font(Font.SANS_SERIF, Font.BOLD, 29);
                    Shape line = font.createGlyphVector(g.getFontRenderContext(), "OPEN ROAD").getOutline(190, 600);
                    g.setStroke(new BasicStroke(4));
                    g.setColor(INK);
                    g.draw(line);
                    g.setColor(Color.WHITE);
                    g.fill(line);
                }
                if ((layers & track) != 0) {
                    g.setColor(Color.WHITE);
                    g.fillRect(0, 736, 600, 3);
                    g.fillOval(146, 725, 25, 25);
                    g.fillPolygon(new int[]{22, 22, 46}, new int[]{756, 784, 770}, 3);
                }
                if ((layers & play) != 0) {
                    paint(g, new Ellipse2D.Double(272, 372, 56, 56), Color.WHITE, 2);
                    g.fillPolygon(new int[]{293, 293, 314}, new int[]{387, 413, 400}, 3);
                }
            } finally { g.dispose(); }
            VideoBounds area = VideoBounds.figure(pixels, w, h);
            if (area.x != 0 || area.width != w || area.y <= 0 || area.y > top
                    || area.y+area.height < h-bottom || area.y+area.height >= h)
                throw new AssertionError("Portrait bounds " + w);
            VideoBounds band = area.window(1);
            String got = VideoPose.read(pixels, w, band.x, band.y, band.width, band.height);
            if (!(people == 1 ? STAND : "").equals(got))
                throw new AssertionError("Portrait " + w + " overlays=" + layers + " people=" + people + " got=" + got);
        }
        if (VideoBounds.inspect(pixels, w, h).height != h)
            throw new AssertionError("General-purpose bounds changed");
        for (int lower : new int[]{0, h/20}) {
            Arrays.fill(pixels, Color.BLACK.getRGB());
            Arrays.fill(pixels, w*(3*h/10), w*(h-lower), 0xff162949);
            if (VideoBounds.figure(pixels, w, h).height != h)
                throw new AssertionError("One-sided or severely uneven margins");
        }
    }

    // A solid scenery stripe can span the visible band. A head crossing
    // the stripe, an interrupted stripe or a clipped second face still veto it.
    private static void horizontalBands() {
        int w = 480, h = 360;
        BufferedImage image = new BufferedImage(w,h,BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        for (int thickness : new int[]{1,4,42}) for (int mode = 0; mode < 8; mode++) {
            Graphics2D g = image.createGraphics();
            try {
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING,RenderingHints.VALUE_ANTIALIAS_ON);
                g.setColor(new Color(0x122445));
                g.fillRect(0,0,w,h);
                for (int y = 0; y < thickness; y++) {
                    g.setColor(new Color(114+y,114+y,114+y));
                    g.fillRect(0,16+y,mode == 2 ? 26 : w,1);
                }
                if (mode == 1) {
                    g.setColor(INK);
                    g.fillRect(w/2,16,4,1);
                }
                figure(g,118,224,1,0,1,Color.LIGHT_GRAY,"single");
                if (mode == 3) figure(g,388,16+thickness+79,.63,0,-1,Color.LIGHT_GRAY,"head");
                if (mode == 4) figure(g,w-1,240,.85,0,-1,Color.LIGHT_GRAY,"head");
                if (mode == 5) {
                    g.setColor(INK);
                    g.fillRect(w-13,16,10,thickness);
                }
                if (mode == 6) {
                    g.setColor(INK);
                    g.fillRect(w/3,16, w/2,thickness);
                }
                if (mode == 7) {
                    g.setColor(INK);
                    g.fillRect(w/2,13,60,thickness+8);
                }
            } finally { g.dispose(); }
            String got = VideoPose.read(pixels,w,0,0,w,h);
            if (!(mode == 0 || mode == 7 ? STAND : "").equals(got))
                throw new AssertionError("Scenery stripe " + thickness + " " + mode + " got " + got);
        }
    }

    private static void filledArrow() {
        int w = 480, h = 360;
        BufferedImage image = new BufferedImage(w,h,BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        for (int mode = 0; mode < 3; mode++) {
            Graphics2D g = image.createGraphics();
            try {
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING,RenderingHints.VALUE_ANTIALIAS_ON);
                g.setColor(new Color(0x142133));
                g.fillRect(0,0,w,h);
                figure(g,118,220,1,0,1,Color.LIGHT_GRAY,"single");
                g.setColor(Color.LIGHT_GRAY);
                g.fillPolygon(new int[]{300,324,324,349,324,324,300},
                        new int[]{169,169,155,180,205,191,191},7);
                if (mode == 1) {
                    g.setColor(INK);
                    g.fillOval(318,177,5,5);
                }
                if (mode == 2) figure(g,397,254,.72,0,-1,Color.LIGHT_GRAY,"head");
            } finally { g.dispose(); }
            String got = VideoPose.read(pixels,w,0,0,w,h);
            if (!(mode == 0 ? STAND : "").equals(got))
                throw new AssertionError("Marker " + mode + " got " + got);
        }
    }

    // A cropped control and a sign can look like extra heads. Repeat at
    // different heights with an eye, a rim, and a real face among letters.
    private static void markerAndSign() {
        int w = 480, h = 360;
        BufferedImage image = new BufferedImage(w,h,BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        StringBuilder failures = new StringBuilder();
        for (int y : new int[]{108, 272}) for (String mode : new String[]{
                "slant", "corner", "eye", "rim", "sign", "face", "gap", "second"}) {
            Graphics2D g = image.createGraphics();
            try {
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING,RenderingHints.VALUE_ANTIALIAS_ON);
                g.setColor(new Color(0x142133));
                g.fillRect(0,0,w,h);
                figure(g,103,220,1,0,1,Color.LIGHT_GRAY,"single");
                if (mode.equals("second")) figure(g,368,220,.87,0,-1,Color.WHITE,"single");
                g.translate(252,y);
                g.setColor(Color.LIGHT_GRAY);
                if (mode.equals("sign") || mode.equals("face") || mode.equals("gap")) {
                    // Draw block capitals directly, independent of host fonts.
                    for (int i : new int[]{-2,-1,1,2}) {
                        int x = i*36-13;
                        if (i>0 && mode.equals("gap")) x += 30;
                        g.fillRect(x,-16,6,32);
                        for (int offset : new int[]{-16,-3,10}) g.fillRect(x,offset,25,6);
                    }
                    if (mode.equals("face")) figure(g,0,90,.7,0,-1,Color.WHITE,"head");
                    else {
                        g.fillOval(-16,-16,32,32);
                        g.setColor(INK);
                        g.fillOval(-6,-6,12,12);
                    }
                } else {
                    if (mode.equals("rim")) paint(g,new Ellipse2D.Double(-32,-32,64,64),Color.LIGHT_GRAY,5);
                    else g.fillOval(-32,-32,64,64);
                    g.setColor(INK);
                    if (mode.equals("eye")) g.fillOval(-3,-12,6,7);
                    if (mode.equals("corner")) g.fillRect(-5,3,40,40);
                    else {
                        g.rotate(.56);
                        g.fillRect(-45,3,90,55);
                    }
                }
            } finally { g.dispose(); }
            String expected = switch (mode) {
                case "slant", "corner", "sign" -> STAND;
                default -> "";
            };
            String got = VideoPose.read(pixels,w,0,0,w,h);
            if (!expected.equals(got)) failures.append(" ").append(mode).append("@").append(y)
                    .append("=[").append(got).append("]");
        }
        if (failures.length()>0) throw new AssertionError("Control or sign" + failures);
    }

    private static void diagnosticStages() {
        int w = 480, h = 360;
        BufferedImage image = new BufferedImage(w,h,BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        Color background = new Color(0x142133);
        for (VideoPose.Miss expected : new VideoPose.Miss[]{null, VideoPose.Miss.BODY_FOOT,
                VideoPose.Miss.BODY_LEG, VideoPose.Miss.BODY_TORSO, VideoPose.Miss.BODY_ANGLE,
                VideoPose.Miss.MULTIPLE_LOW_NONE, VideoPose.Miss.MULTIPLE_LOW_ONE,
                VideoPose.Miss.MULTIPLE_BODY}) {
            Graphics2D g = image.createGraphics();
            try {
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING,RenderingHints.VALUE_ANTIALIAS_ON);
                g.setColor(background);
                g.fillRect(0,0,w,h);
                boolean head = expected == VideoPose.Miss.BODY_FOOT || expected == VideoPose.Miss.BODY_LEG
                        || expected == VideoPose.Miss.MULTIPLE_LOW_NONE;
                figure(g,126,220,1,expected == VideoPose.Miss.BODY_ANGLE ? 18 : 0,
                        1,Color.LIGHT_GRAY,head ? "head" : "single");
                if (expected == VideoPose.Miss.BODY_LEG) {
                    g.setColor(Color.LIGHT_GRAY);
                    g.fillRect(114,260,35,6);
                } else if (expected == VideoPose.Miss.BODY_TORSO) {
                    g.setColor(background);
                    g.fillRect(90,122,80,82);
                } else if (expected == VideoPose.Miss.MULTIPLE_LOW_NONE || expected == VideoPose.Miss.MULTIPLE_LOW_ONE) {
                    figure(g,365,370,.8,0,-1,Color.WHITE,"head");
                } else if (expected == VideoPose.Miss.MULTIPLE_BODY) {
                    figure(g,365,210,.8,0,-1,Color.WHITE,"single");
                }
            } finally { g.dispose(); }
            String plain = VideoPose.read(pixels,w,0,0,w,h);
            VideoPose.Miss[] reason = {null};
            String result = VideoPose.read(pixels,w,0,0,w,h,m -> {
                if (reason[0] != null) throw new AssertionError("Duplicate pose diagnostic");
                reason[0] = m;
            });
            if (!plain.equals(result) || !(expected == null ? STAND : "").equals(result) || reason[0] != expected)
                throw new AssertionError("Expected " + expected + ", got " + reason[0] + " [" + result + "]");
        }
    }

    private static void privateCandidates() {
        int w = 480, h = 360;
        BufferedImage image = new BufferedImage(w,h,BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        for (String mode : new String[]{"normal", "lean", "reverse", "dim", "alone", "upper", "third",
                "same-pose", "two", "eyes", "masked", "fringe", "incomplete", "covered", "edge",
                "precheck", "limit", "conflict", "tiny-face", "tiny-face-dim", "isolated-small-face"}) {
            Graphics2D g = image.createGraphics();
            try {
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING,RenderingHints.VALUE_ANTIALIAS_ON);
                g.setColor(new Color(0x142133));
                g.fillRect(0,0,w,h);
                if (mode.equals("reverse")) figure(g,105,305,.42,0,1,Color.LIGHT_GRAY,"single");
                else figure(g,126,220,1,mode.equals("lean") ? -39 : 0,1,Color.LIGHT_GRAY,
                        mode.equals("incomplete") ? "head" : "single");
                if (mode.equals("two")) figure(g,350,220,1,0,-1,Color.WHITE,"single");
                else if (mode.equals("eyes")) figure(g,350,370,.8,0,-1,Color.WHITE,"head");
                else if (mode.equals("masked") || mode.equals("fringe")) {
                    paint(g,new Ellipse2D.Double(330,224,40,40),Color.LIGHT_GRAY,4);
                    if (mode.equals("masked")) {
                        g.fillOval(341,238,5,8);
                        g.fillOval(354,239,5,8);
                        g.fillRect(320,250,60,30);
                    } else {
                        g.fillPolygon(new int[]{334,351,361},new int[]{229,245,227},3);
                    }
                }
                else if (mode.equals("conflict")) {
                    // Two different torso directions run to the same head.
                    for (int side : new int[]{-1,1}) {
                        double r = Math.toRadians(40);
                        figure(g,350+side*64.5*Math.sin(r),245+64.5*Math.cos(r),.5,-side*40,side,
                                Color.WHITE,"single");
                    }
                } else if (!mode.equals("alone") && !mode.equals("isolated-small-face")) {
                    int y = mode.equals("upper") ? 121 : 240;
                    g.setColor(Color.LIGHT_GRAY);
                    g.fillOval(334,y-16,32,32);
                    g.setColor(INK);
                    g.fillOval(344,y-6,12,12);
                }
                switch (mode) {
                    case "tiny-face", "tiny-face-dim", "isolated-small-face" -> {
                        paint(g,new Ellipse2D.Double(251,260,12,12),Color.WHITE,1);
                        g.setColor(mode.equals("tiny-face") ? INK : new Color(0x494949));
                        g.fillRect(257,264,2,3);
                    }
                    case "third" -> figure(g,248,371,.55,0,-1,Color.WHITE,"head");
                    case "same-pose" -> figure(g,254,313,.35,0,-1,Color.WHITE,"single");
                    case "covered" -> {
                        g.setColor(INK);
                        g.fillRect(70,123,95,168);
                    }
                    case "edge" -> figure(g,w-1,260,.7,0,-1,Color.WHITE,"head");
                    case "precheck" -> {
                        // A dark neutral peak forces the original-exposure veto.
                        g.setColor(new Color(0x222222));
                        g.fillRect(206,40,32,32);
                    }
                    case "dim" -> {
                        g.setColor(new Color(0,0,0,217));
                        g.fillRect(0,0,w,h);
                    }
                    case "limit" -> {
                        g.setColor(Color.LIGHT_GRAY);
                        for (int i = 0; i < 10; i++) for (int j = 0; j < 8; j++)
                            g.fillRect(225+24*i,290+4*j,18,1);
                    }
                }
            } finally { g.dispose(); }
            VideoPose.Miss[] original = {null};
            String plain = VideoPose.read(pixels,w,0,0,w,h,m -> original[0] = m);
            if (mode.equals("isolated-small-face") && !plain.isEmpty())
                throw new AssertionError("A small face must also prevent direct readout");
            String expected = switch (mode) {
                case "normal", "reverse", "dim" -> STAND;
                case "lean" -> LEFT;
                default -> null;
            };
            switch (mode) {
                case "third", "same-pose", "eyes", "masked", "fringe", "limit", "conflict", "precheck" -> {
                    if (original[0] != VideoPose.Miss.MULTIPLE_LOW_ONE)
                        throw new AssertionError(mode + " did not reach the low candidate gate");
                }
            }
            for (boolean trace : new boolean[]{false,true}) {
                VideoPose.Miss[] reason = {null};
                String[] hint = {null};
                String result = VideoPose.read(pixels,w,0,0,w,h,trace ? m -> reason[0] = m : null,s -> {
                    if (hint[0] != null || s == null) throw new AssertionError("Invalid candidate " + mode);
                    hint[0] = s;
                });
                if (!result.equals(plain) || (trace && reason[0] != original[0])
                        || !java.util.Objects.equals(expected,hint[0])
                        || (expected != null && (!result.isEmpty() || original[0] != VideoPose.Miss.MULTIPLE_LOW_ONE)))
                    throw new AssertionError(mode + " result=[" + result + "] miss=" + original[0] + " hint=" + hint[0]);
            }
        }
    }

    private static void dimPlayer() {
        int w = 480, h = 360;
        BufferedImage image = new BufferedImage(w,h,BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt) image.getRaster().getDataBuffer()).getData();
        for (int angle : new int[]{-40,40}) for (int mode = 0; mode < 6; mode++) {
            Graphics2D g = image.createGraphics();
            try {
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING,RenderingHints.VALUE_ANTIALIAS_ON);
                g.setColor(new Color(0x122445));
                g.fillRect(0,0,w,h);
                if (mode != 0) figure(g,163,205,1,angle,1,Color.LIGHT_GRAY,mode==4?"head":"single");
                if (mode == 2) figure(g,359,185,.74,-angle,-1,Color.LIGHT_GRAY,"single");
                g.setColor(new Color(0,0,0,217));
                g.fillRect(0,0,w,h);
                if (mode == 3) figure(g,374,185,.74,0,-1,Color.WHITE,"single");
                if (mode == 5) {
                    g.setColor(Color.WHITE);
                    g.setFont(new Font(Font.SANS_SERIF,Font.BOLD,22));
                    g.drawString("THE SKY IS BLUE",110,338);
                }
            } finally { g.dispose(); }
            int[] before = pixels.clone();
            String expected = mode == 1 || mode == 5 ? (angle < 0 ? LEFT : RIGHT) : "";
            String got = VideoPose.read(pixels,w,0,0,w,h);
            if (!expected.equals(got) || !Arrays.equals(before,pixels))
                throw new AssertionError("Dark overlay " + mode + " " + angle + " got " + got);
        }
    }

    // The ambiguous lower mark blocks a local answer and a verifier
    // candidate. A measured angle may only reject contradictory speech.
    private static void disputedDirection() {
        int w = 480, h = 360;
        BufferedImage image = new BufferedImage(w,h,BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt)image.getRaster().getDataBuffer()).getData();
        for (int angle : new int[]{-39,39,-39}) for (int facing : new int[]{-1,1}) {
            Graphics2D g = image.createGraphics();
            try {
                g.setRenderingHint(RenderingHints.KEY_ANTIALIASING,RenderingHints.VALUE_ANTIALIAS_ON);
                g.setColor(new Color(0x142133));
                g.fillRect(0,0,w,h);
                figure(g,144,220,1,angle,facing,Color.LIGHT_GRAY,"single");
                g.setColor(Color.LIGHT_GRAY);
                g.fillOval(334,224,32,32);
                g.setColor(INK);
                g.fillOval(344,234,12,12);
                paint(g,new Ellipse2D.Double(268,260,12,12),Color.WHITE,1);
                g.setColor(new Color(0x494949));
                g.fillRect(274,264,2,3);
            } finally { g.dispose(); }
            int[] before = pixels.clone();
            String[] veto = {null};
            String answer = VideoPose.read(pixels,w,0,0,w,h,null,
                    pose -> { throw new AssertionError("Ambiguous candidate"); },null,p -> veto[0]=p);
            if (!answer.isEmpty() || !(angle < 0 ? LEFT : RIGHT).equals(veto[0])
                    || !Arrays.equals(before,pixels)) throw new AssertionError("Lost angle " + angle + "/" + facing);
            Arrays.fill(pixels,0xff111111);
            VideoPose.read(pixels,w,0,0,w,h,null,null,null,
                    pose -> { throw new AssertionError("Stale angle"); });
        }
    }

    private static void regionSubject() {
        int w = 562, h = 450;
        BufferedImage image = new BufferedImage(w,h,BufferedImage.TYPE_INT_ARGB);
        int[] pixels = ((DataBufferInt)image.getRaster().getDataBuffer()).getData();
        for (int side : new int[]{-1,1}) for (int facing : new int[]{-1,1}) {
            for (String type : new String[]{"full","overlap","icon","tiny","cropped"}) {
                Graphics2D g = image.createGraphics();
                try {
                    g.setRenderingHint(RenderingHints.KEY_ANTIALIASING,RenderingHints.VALUE_ANTIALIAS_ON);
                    g.setColor(new Color(0x162343));
                    g.fillRect(0,0,w,h);
                    int y = type.equals("overlap") ? (side < 0 ? 345 : 165) : (side < 0 ? 218 : 277);
                    int x = type.equals("icon") ? 31 : type.equals("cropped") ? 4 : 280;
                    figure(g,x,y,type.equals("tiny") ? .42 : .85,0,facing,Color.WHITE,"single");
                } finally { g.dispose(); }
                boolean found = VideoPose.hasSubject(pixels,w,0,0,w,h,side);
                if (found != type.equals("full") || VideoPose.hasSubject(pixels,w,0,0,w,h,0))
                    throw new AssertionError("Regional subject " + side + " " + type);
            }
        }
    }

    public static void main(String[] args) {
        disputedDirection();
        regionSubject();
        privateCandidates();
        diagnosticStages();
        markerAndSign();
        horizontalBands();
        filledArrow();
        dimPlayer();
        thinRim();
        playerControls();
        overlayOrSecondHead();
        midFrameCaptions();
        portraitPlayer(593, 1340);
        portraitPlayer(566, 1280);
        verbose = Arrays.asList(args).contains("--verbose");
        int[] blank = new int[300*300];
        if (!VideoPose.read(null, 300, 0, 0, 300, 300).isEmpty()
                || !VideoPose.read(blank, 300, 1, 0, 300, 300).isEmpty()
                || !VideoPose.read(blank, 300, -1, 0, 300, 300).isEmpty()
                || !VideoPose.read(blank, 300, 0, 0, Integer.MAX_VALUE, 300).isEmpty()
                || !VideoPose.read(blank, 300, 0, 0, 300, 300).isEmpty())
            throw new AssertionError("Invalid or partially transparent input");
        for (View v : VIEWS) run(v);
        int ok = 0, wrong = 0, miss = 0, rejected = 0, falsePositive = 0, unseen = 0;
        for (Map.Entry<String, Counts> entry : STATS.entrySet()) {
            Counts c = entry.getValue();
            String kind = entry.getKey();
            if (Arrays.asList(NEGATIVES).contains(kind)) {
                System.out.printf("%s rejected=%d falsePositive=%d%n", kind, c.right, c.wrong);
                rejected += c.right;
                falsePositive += c.wrong;
            } else {
                System.out.printf("%s correct=%d wrong=%d missed=%d%n", kind, c.right, c.wrong, c.missed);
                ok += c.right;
                wrong += c.wrong;
                miss += c.missed;
                if (c.right == 0) unseen++;
            }
        }
        System.out.printf("positive=%d correct=%d wrong=%d missed=%d negative=%d rejected=%d falsePositive=%d%n",
                ok + wrong + miss, ok, wrong, miss, rejected + falsePositive, rejected, falsePositive);
        if (wrong + falsePositive + unseen > 0 || ok < 600)
            throw new AssertionError("Wrong answer, false positive or unrecognized pose class");
    }
}
