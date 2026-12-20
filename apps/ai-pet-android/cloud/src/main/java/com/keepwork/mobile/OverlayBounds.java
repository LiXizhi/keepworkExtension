package com.keepwork.mobile;

/** Placement in the usable window frame. Positions refer to the top-left of each view. */
final class OverlayBounds {
    final int width, height, maxX, maxY;
    private final int petWidth, petHeight;

    OverlayBounds(int width, int height, int petWidth, int petHeight) {
        this.width = Math.max(width, petWidth);
        this.height = Math.max(height, petHeight);
        this.petWidth = petWidth;
        this.petHeight = petHeight;
        maxX = this.width - petWidth;
        maxY = this.height - petHeight;
    }

    int clampX(int x) { return Math.max(0, Math.min(maxX, x)); }
    int clampY(int y) { return Math.max(0, Math.min(maxY, y)); }
    boolean onLeft(int x) { return x <= maxX / 2; }
    int edgeX(boolean left) { return left ? 0 : maxX; }

    /** Largest square leaving room for the controls either beside or below an edge-docked pet.
     * A visible card also needs room to scroll. Only the temporary window is fitted. */
    int fitEdgePet(int preferred, int minimum, int dockWidth, int dockHeight, int gap, int popupSpace) {
        int beside = width - dockWidth - 2 * gap;
        int floor = Math.min(minimum, preferred);
        int row = beside >= floor ? Math.max(dockHeight, floor) : dockHeight + gap + floor;
        int reserve = Math.min(popupSpace, Math.max(0, height - row));
        int side = Math.min(beside, height - reserve);
        int stack = Math.min(width, height - reserve - dockHeight - gap);
        return Math.max(1, Math.min(preferred, Math.max(side, stack)));
    }

    static final class Placement {
        final int petY, dockX, dockY, popupY, popupHeight;
        Placement(int petY, int dockX, int dockY, int popupY, int popupHeight) {
            this.petY = petY;
            this.dockX = dockX;
            this.dockY = dockY;
            this.popupY = popupY;
            this.popupHeight = popupHeight;
        }
    }

    Placement place(int x, int y, int dockWidth, int dockHeight, int popupHeight, int gap) {
        // Use the space *beside* this pet, not the total screen width. A restored
        // position can be well inside the frame after a size or orientation change.
        boolean left = onLeft(x);
        int room = left ? width - x - petWidth : x;
        boolean below = room < dockWidth + 2 * gap;
        int dockX = below ? (left ? gap : width - dockWidth - gap)
                : left ? x + petWidth + gap : x - dockWidth - gap;

        // Center the shorter view on a shared row. Stack both heights only once
        // on a narrow display and reserve the remaining area for scrollable chat.
        int rowHeight = below ? petHeight + gap + dockHeight : Math.max(petHeight, dockHeight);
        int petOffset = below ? 0 : (rowHeight - petHeight) / 2;
        int dockOffset = below ? petHeight + gap : (rowHeight - dockHeight) / 2;
        int maxTop = Math.max(0, height - rowHeight);
        int h = Math.min(popupHeight, Math.max(0, maxTop - gap));
        int minTop = h == 0 ? 0 : h + gap;
        int top = Math.max(minTop, Math.min(y - petOffset, maxTop));
        return new Placement(top + petOffset, dockX, top + dockOffset,
                h == 0 ? 0 : top - h - gap, h);
    }
}
