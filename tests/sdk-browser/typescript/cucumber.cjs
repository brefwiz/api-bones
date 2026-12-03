// SPDX-License-Identifier: MIT
// The sdk-browser-host contract lives beside this lane, at ../features. The
// steps are generated (generated/steps.ts) and carry no per-scenario logic;
// the support module is the lane host: fixtures, the two origins, Chromium and
// the census.
module.exports = {
  default: {
    paths: ["../features/sdk_browser_host.feature"],
    import: ["support/host.ts", "generated/steps.ts"],
    strict: true,
    format: ["progress", "summary:/dev/stderr"],
    publishQuiet: true,
  },
};
