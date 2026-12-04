// SPDX-License-Identifier: MIT
// The holder of a browser session for a host that is not a browser. The core
// reads and writes the bytes of a `bones.sdk.v1.CookieJarState`; this file
// keeps them, and decodes them for a caller that asks which cookies are held.
import { create, fromBinary, toBinary } from "@bufbuild/protobuf";
import { CookieJarStateSchema } from "./generated/bones/sdk/v1/boundary_pb.js";
import type { SdkCookieJar } from "./session.js";

/** A holder whose inspection and serialisation show no value. */
export function cookieJar(pageOrigin?: string): SdkCookieJar {
  let held = toBinary(CookieJarStateSchema, create(CookieJarStateSchema, { origin: pageOrigin ?? "" }));
  const state = () => fromBinary(CookieJarStateSchema, held);
  return {
    store: {
      load: () => held,
      store: (bytes) => {
        held = bytes.slice();
      },
    },
    get origin() {
      const origin = state().origin;
      return origin === "" ? undefined : origin;
    },
    cookies: () => state().cookies.map(({ name, value }) => ({ name, value })),
  };
}
