package com.keepwork.mobile;

/** Small Android-free rules for the temporary card, also exercised on the JVM. */
final class CardProbe {
    static final int MAX_TURNS = 5;
    static int wav(int turn) {
        if (turn < 1 || turn > MAX_TURNS) throw new IllegalArgumentException();
        return turn == 1 ? 1 : turn % 2 == 0 ? 2 : 3;
    }

    /** Parent descriptions and child TextViews can name one clickable tile. */
    static final class Selection<T> {
        T tile;
        boolean ambiguous;
        void add(T target) {
            if (target == null || (tile != null && !tile.equals(target))) ambiguous = true;
            else tile = target;
        }
        boolean ready(T prior) {
            return !ambiguous && tile != null && tile.equals(prior);
        }
    }

    // Return only a fixed schema of bits for the known synthetic prompts.
    // Never log a transcript, unknown fragments, hashes or a length.
    static String promptFlags(int wav, String text) {
        if (wav < 1 || wav > 3 || text == null || text.length() > 96) return "";
        String s = text.replaceAll("[\\p{P}\\p{Z}\\s]+", "")
                .replace('換','换').replace('頁','页').replace('機','机')
                .replace('顏','颜').replace('數','数').replace('號','号')
                .replace('圖','图').replace('狀','状').replace('說','说');
        if (!(s.contains("颜色") && s.contains("形状") &&
                (s.contains("数字") || s.contains("号码")))) return "";
        if (wav == 1 && !(s.contains("看") && s.contains("直接") && s.contains("图形"))) return "";
        if (wav == 2 && !(s.contains("重新看") || (s.contains("只说") && s.contains("换")))) return "";
        if (wav == 3 && !(s.contains("再看") && s.contains("告诉"))) return "";
        return "ASR wav=" + wav
                + " page=" + bit(wav == 2 && (s.contains("换页") || s.contains("换了页")))
                + " night=" + bit(wav == 2 && s.contains("换夜"))
                + " liquid=" + bit(wav == 2 && s.contains("换液"))
                + " screen=" + bit(s.contains("屏"))
                + " phone=" + bit(s.contains("手机"))
                + " again=" + bit(s.contains("重新看") || s.contains("再看"));
    }

    private static int bit(boolean on) { return on ? 1 : 0; }
}
