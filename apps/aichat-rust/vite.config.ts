import { defineConfig } from "vite";
import { resolve } from "node:path";
import { createRequire } from "node:module";

// Keep this CommonJS helper outside Vite's bundled ESM configuration.
const devServer = createRequire(import.meta.url)("./scripts/dev-server.cjs");

export default defineConfig({
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port: 1430,
    strictPort: true,
    // `cargo run` rewrites tens of thousands of files under src-tauri/target
    // while a dev window is open. Watching them stalls every panel request for
    // tens of seconds, so only frontend sources stay watched. A stale
    // `node_modules.*` backup beside the real one is just as large.
    watch: { ignored: ["**/src-tauri/target/**", "**/node_modules*/**"] },
  },
  plugins: [devServer.devIdentityPlugin(__dirname)],
  build: {
    target: "safari15",
    outDir: "dist",
    emptyOutDir: true,
    chunkSizeWarningLimit: 2000,
    rollupOptions: {
      input: {
        main: resolve(__dirname, "index.html"),
        pet: resolve(__dirname, "pet.html"),
        updates: resolve(__dirname, "updates.html"),
        remoteVoice: resolve(__dirname, "remote-voice.html"),
        bumiControl: resolve(__dirname, "bumi-control.html"),
        bumiClassroom: resolve(__dirname, "bumi-classroom.html"),
      },
    },
  },
});
