import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Two consoles share one design system and one build:
//
//   index.html    the router console, served by the agent's nginx
//   central.html  the platform console, served by the operator
//
// The router console calls the agent through the same-origin /api proxy. The
// Central console asks for its service address at sign-in, because Central
// runs on a different host.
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
    rollupOptions: {
      input: {
        main: "index.html",
        central: "central.html",
      },
    },
  },
});
