package com.keepwork.mobile;

public final class OverlayBoundsTest {
    private static void check(boolean pass) {
        if (!pass) throw new AssertionError();
    }

    private static void verify(OverlayBounds b, int x, int y, int dw, int dh, int h) {
        OverlayBounds.Placement p = b.place(x, y, dw, dh, h, 14);
        check(p.petY >= 0 && p.petY <= b.maxY);
        check(p.dockX >= 0 && p.dockX + dw <= b.width);
        check(p.dockY >= 0 && p.dockY + dh <= b.height);
        check(p.popupY >= 0 && p.popupHeight <= h);
        check(p.popupY + p.popupHeight <= Math.min(p.petY, p.dockY));
        check(p.dockX + dw <= x || p.dockX >= x + b.width - b.maxX
                || p.dockY >= p.petY + b.height - b.maxY);
    }

    public static void main(String[] args) {
        // An explicit large size must not push the toolbar off a short or narrow screen.
        for (int w : new int[]{660, 900, 1080, 1650, 2200}) {
            for (int h : new int[]{560, 820, 1150, 2210}) {
                OverlayBounds frame = new OverlayBounds(w, h, 0, 0);
                for (int dw : new int[]{250, w - 28}) {
                    for (int size : new int[]{242, 330, 440, 660, 1100}) {
                        int normal = frame.fitEdgePet(size, 242, dw, 266, 14, 0);
                        for (int popup : new int[]{0, 230, 800}) {
                            int edge = frame.fitEdgePet(size, 242, dw, 266, 14,
                                    popup == 0 ? 0 : Math.min(popup, 429) + 14);
                            check(edge >= 242 && edge <= normal && normal <= size);
                            OverlayBounds fitted = new OverlayBounds(w, h, edge, edge);
                            check(fitted.width == w && fitted.height == h);
                            for (int x : new int[]{0, fitted.maxX}) {
                                verify(fitted, x, 0, dw, 266, popup);
                                verify(fitted, x, fitted.maxY, dw, 266, popup);
                                if (popup != 0) check(fitted.place(x, 0, dw, 266, popup, 14).popupHeight > 0);
                            }
                        }
                        check(frame.fitEdgePet(size, 242, dw, 266, 14, 0) == normal);
                    }
                }
            }
        }
        OverlayBounds phone = new OverlayBounds(1080, 2460 - 104 - 130, 242, 242);
        boolean oldLeft = phone.onLeft(552);
        check(phone.edgeX(oldLeft) == 838 && phone.edgeX(phone.onLeft(0)) == 0);
        check(phone.place(838, 1304, 640, 266, 810, 14).petY == 1304);
        check(phone.place(552, 1304, 640, 266, 810, 14).dockY > 1304 + 242);
        OverlayBounds landscape = new OverlayBounds(2226, 1080 - 104, 242, 242);
        check(landscape.edgeX(oldLeft) == 1984);
        check(landscape.edgeX(true) == 0);
        for (OverlayBounds b : new OverlayBounds[]{phone, landscape}) {
            for (int x : new int[]{0, 552, b.maxX / 2, b.maxX}) {
                for (int y : new int[]{-25, 0, 1304, b.maxY, 2600}) {
                    for (int w : new int[]{220, 640, 900}) {
                        for (int h : new int[]{0, 200, 810, 1500}) {
                            verify(b, x, y, w, 266, h);
                            verify(b, x, y, w, 123, h);
                        }
                    }
                }
            }
        }
        System.out.println("Overlay edge restoration, rotation and non-overlap checks passed");
    }
}
