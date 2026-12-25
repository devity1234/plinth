import { resolve } from "node:path";
import { defineConfig } from "vite";

const at = (f: string) => resolve(import.meta.dirname, f);

/** Plinth's website. It draws prints with the same code as the app. item.html is a pattern that gallery/build.py fills in for every design. */
export default defineConfig({
  root: import.meta.dirname,
  base: "/plinth/",
  clearScreen: false,
  server: { port: 5198, strictPort: true },
  build: { target: "es2022", outDir: at("../dist-site"), emptyOutDir: true, chunkSizeWarningLimit: 1200, rollupOptions: { input: [at("index.html"), at("gallery/index.html"), at("item.html")] } },
  worker: { format: "es" },
});
