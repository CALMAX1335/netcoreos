import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The console is served by the router's web server, which proxies /api to the
// agent on loopback. In development the same proxy is used, so no token ever
// leaves the device.
export default defineConfig({
  plugins: [react()],
  server: {
    port: 5173,
    proxy: {
      "/api": {
        target: "http://127.0.0.1:8080",
        changeOrigin: false,
        ws: true,
      },
    },
  },
  build: {
    outDir: "dist",
    sourcemap: false,
  },
});
