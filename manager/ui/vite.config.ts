import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The manager UI runs inside the Tauri webview. In dev it talks to the same
// Tauri commands through the IPC bridge; the Vite server only serves the
// bundle, so there is no proxy here.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 5175,
    strictPort: true,
  },
  build: {
    outDir: "dist",
    sourcemap: false,
  },
});
