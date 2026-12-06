// SPDX-License-Identifier: MIT
// The `node` entry of the package: the runtime, the exchange the wasm core sends its requests through, and the cookie jar a session outside a browser holds.
import { cookieJar } from "./cookie-jar.js";
import { installNodeExchange } from "./node-exchange.js";
import { installEntryCookieJar } from "./session.js";

installNodeExchange();
installEntryCookieJar(() => cookieJar());

export * from "./index.js";
export { cookieJar };
export type { Exchange, ExchangeConnect, ExchangeRequest, ExchangeResponse, ExchangeWire, NodeExchange, TlsMaterial } from "./node-exchange.js";
