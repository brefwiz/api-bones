// SPDX-License-Identifier: MIT
// The census arithmetic of the browser lane host: which endpoints the
// sdk-browser-host exports serve and which of them no scenario reached.

/** The `pkg.Svc/Method` endpoints of the exports `methods` (the content of l2-methods.json) names for `surface`. */
export function endpointsOfSurface(methods: string, surface: string): string[] {
  const document = JSON.parse(methods) as { methods?: { surface?: string; endpoints?: string[] }[] };
  const endpoints = (document.methods ?? []).filter((m) => m.surface === surface).flatMap((m) => m.endpoints ?? []);
  return [...new Set(endpoints)].sort();
}

/**
 * The endpoints the census requires a scenario to reach: those of `surface`.
 * A document that names none fails the lane, naming the surface, since the
 * census would otherwise require nothing and pass.
 */
export function requiredEndpoints(methods: string, surface: string): string[] {
  const required = endpointsOfSurface(methods, surface);
  if (required.length === 0) {
    throw new Error(
      `sdk-call-typescript-browser: l2-methods.json names no endpoint for the ${surface} surface, so the census would require nothing`,
    );
  }
  return required;
}

/** The `endpoints` that no request path of `paths` reaches. */
export function unreached(endpoints: string[], paths: Iterable<string>): string[] {
  const reached = new Set(paths);
  return endpoints.filter((endpoint) => !reached.has(`/${endpoint}`));
}
