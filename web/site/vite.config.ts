import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { defineConfig, type Plugin } from "vite";

const at = (f: string) => resolve(import.meta.dirname, f);

/** Writes release.json, and stops the build when a download button points to a file the newest release does not have. */
const release: Plugin = {
  name: "plinth-release",
  apply: "build",
  async generateBundle() {
    const token = process.env.GITHUB_TOKEN;
    const r = await fetch("https://api.github.com/repos/devity1234/plinth/releases/latest", { headers: { "User-Agent": "plinth-site", ...(token ? { Authorization: `Bearer ${token}` } : {}) } });
    if (!r.ok) throw new Error(`GitHub did not say what the newest release is (${r.status})`);
    const { tag_name, assets } = (await r.json()) as { tag_name: string; assets: { name: string; size: number }[] };
    const sizes = Object.fromEntries(assets.map((a) => [a.name, a.size]));
    const page = readFileSync(at("index.html"), "utf8");
    const wanted = [...page.matchAll(/data-file="([^"]+)"|latest\/download\/([\w.-]+)/g)].map((m) => m[1] ?? m[2]);
    const gone = wanted.filter((f) => !sizes[f]);
    if (gone.length) throw new Error(`${tag_name} does not have ${gone.join(", ")}`);
    this.emitFile({ type: "asset", fileName: "release.json", source: JSON.stringify({ version: tag_name.replace(/^v/, ""), sizes }) });
  },
};

/** Plinth's website. It draws prints with the same code as the app. item.html is a pattern that gallery/build.py fills in for every design. */
export default defineConfig({
  root: import.meta.dirname,
  base: "/plinth/",
  plugins: [release],
  clearScreen: false,
  server: { port: 5198, strictPort: true },
  build: { target: "es2022", outDir: at("../dist-site"), emptyOutDir: true, chunkSizeWarningLimit: 1200, rollupOptions: { input: [at("index.html"), at("gallery/index.html"), at("item.html")] } },
  worker: { format: "es" },
});
