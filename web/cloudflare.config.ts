import { defineConfig } from "cf/config";

export default defineConfig({
  worker: {
    name: "markdown-note",
    compatibilityDate: "2026-12-27",
  },
});
