import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: { port: 5199, strictPort: true, proxy: { "/api": { target: process.env.PLINTH_URL ?? "http://127.0.0.1:7337", ws: true } } },
  build: { target: "es2022", chunkSizeWarningLimit: 1200 },
});
