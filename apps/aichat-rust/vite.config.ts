import { defineConfig } from "vite";
import { resolve } from "node:path";
import { createRequire } from "node:module";

// Keep this CommonJS helper outside Vite's bundled ESM configuration.
const requireCjs = createRequire(import.meta.url);
const devServer = requireCjs("./scripts/dev-server.cjs");
const { loadBrandConfig } = requireCjs("../../scripts/lib/brand-config.cjs");
const brand = loadBrandConfig();
// A reviewed host record pins experiment resources before either dev serving or bundling.
const { verifyAiniangAssets, verifyWorkActions, verifyWorkScenes } = requireCjs("./scripts/check-ainiang-assets.cjs");
verifyAiniangAssets();
verifyWorkActions();
verifyWorkScenes();

const lightBundle = process.env.AICHAT_LIGHT_BUNDLE === "1";

const lightBundlePlugin = {
  name: "aichat-light-bundle",
  enforce: "pre" as const,
  transform(code: string, id: string) {
    if (!lightBundle || !id.endsWith("ainiangPet.ts")) return null;
    return code.replace(
      "['../assets/ainiang/*/*.png', '../assets/work-actions/*/*.{png,webp}', '../assets/work-scenes/*/*.webp']",
      "['../assets/ainiang/*/*.png']"
    );
  },
};

// Three desktop windows: main fallback/shell, floating pet, and update center.
export default defineConfig({
  clearScreen: false,
  define: {
    __BAIFAN_ENTRY_URL__: JSON.stringify(brand.web.chatEntryUrl),
    __BAIFAN_MCP_PORT__: JSON.stringify(brand.local.mcpPort),
    __BAIFAN_DISPLAY_NAME__: JSON.stringify(brand.brand.displayName),
    __BAIFAN_DISPLAY_NAME_EN__: JSON.stringify(brand.brand.displayNameEn || "Baifan"),
    __BAIFAN_HIDE_ORIGIN__: JSON.stringify(brand.brand.hideOriginInUi !== false),
    __BAIFAN_DESKTOP_AUTO_UPDATE__: JSON.stringify(Boolean(brand.updates?.desktopAutoUpdateEnabled)),
  },
  server: { host: "127.0.0.1", port: 1430, strictPort: true },
  plugins: [lightBundlePlugin, devServer.devIdentityPlugin(__dirname)],
  build: {
    target: "safari15",
    outDir: process.env.AICHAT_OUT_DIR || "dist",
    emptyOutDir: true,
    chunkSizeWarningLimit: 2000,
    rollupOptions: {
      input: {
        main: resolve(__dirname, "index.html"),
        pet: resolve(__dirname, "pet.html"),
        updates: resolve(__dirname, "updates.html"),
        remoteVoice: resolve(__dirname, "remote-voice.html"),
      },
    },
  },
});
