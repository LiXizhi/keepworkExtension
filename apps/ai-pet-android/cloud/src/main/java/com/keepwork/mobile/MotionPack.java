package com.keepwork.mobile;

/** Only these fixed role IDs can resolve an offline animation directory. */
enum MotionPack {
    DRAGON("gpt", "dragon", true),
    FISH("deepseek", "fish", false);

    final String roleId;
    final String folder;
    final boolean hasSound;

    MotionPack(String roleId, String folder, boolean hasSound) {
        this.roleId = roleId;
        this.folder = folder;
        this.hasSound = hasSound;
    }

    static MotionPack forRole(String id) {
        if (DRAGON.roleId.equals(id)) return DRAGON;
        if (FISH.roleId.equals(id)) return FISH;
        return null;
    }

    String catalog() { return folder + "-catalog.tsv"; }
}
