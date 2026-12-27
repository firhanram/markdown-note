import { bindings, defineConfig, exports } from "cf/config";
import * as entrypoint from "./worker/index.js" with { type: "cf-worker" };

export default defineConfig({
  worker: {
    name: "markdown-note",
    compatibilityDate: "2026-12-27",
    entrypoint,
    assets: { runWorkerFirst: ["/api/*"] },
    env: {
      // The Cloudflare Access application in front of this Worker. The Worker checks the token
      // Access signs as well, so the API stays closed if Access is ever turned off.
      ACCESS_TEAM_DOMAIN: bindings.text("hanlabs.cloudflareaccess.com"),
      ACCESS_AUD: bindings.text("50c0a66cec7ad1575821257738e806bd92b8ce6bfb0e18ec433e856a0cf69851"),
    },
    exports: {
      Vault: exports.durableObject({ storage: "sqlite" }),
    },
  },
});
