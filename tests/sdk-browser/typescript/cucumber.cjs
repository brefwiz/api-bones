// SPDX-License-Identifier: MIT
// The sdk-browser-host contract lives beside this lane, at ../features. The
// steps are generated (generated/steps.ts, with the page module they run in
// generated/pages.ts); the support module is the lane host: fixtures, the two
// origins, Chromium, the world of a scenario and the census.
module.exports = {
  default: {
    paths: ["../features/sdk_browser_host.feature"],
    import: ["support/host.ts", "generated/steps.ts"],
    strict: true,
    format: ["progress", "summary:/dev/stderr"],
    publishQuiet: true,
  },
};
