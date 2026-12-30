// SPDX-License-Identifier: MIT
//
// Runtime-agnostic entry point: the policy contract and retry maths shared by
// both adapters. Importing this pulls in neither `@connectrpc/connect-web` nor
// `@connectrpc/connect-node`, so a consumer that only needs the types or the
// policy helpers never acquires a runtime it cannot use.
//
// Transports live behind explicit subpaths, so the runtime is a deliberate
// choice at the composition root rather than something resolved by accident:
//
//   import { configureConnectTransport }     from "@brefwiz/api-bones-connect/web";
//   import { configureNodeConnectTransport } from "@brefwiz/api-bones-connect/node";

// The Connect error vocabulary this package's predicates classify. Re-exported
// so a consumer reasoning about retry eligibility takes the code and the error
// type from the same place as the predicates that read them.
export { Code, ConnectError } from "@connectrpc/connect";
export {
  DEFAULT_BACKOFF,
  computeBackoffDelay,
  resolveBackoff,
  type BackoffConfig,
  type BackoffOptions,
} from "./backoff.js";

export {
  ErrorArgError,
  MAX_ERROR_ARGS,
  MAX_ERROR_ARG_STRING_BYTES,
  validateErrorArgs,
  type ErrorArg,
  type ErrorArgReason,
  type ErrorArgRule,
} from "./error-args.js";
export { encodeErrorInfo, encodeValidationFailure } from "./error-encode.js";
export {
  BonesError,
  ERROR_INFO_TYPE,
  MAX_ERROR_INFOS,
  decodeErrorInfo,
  decodeValidationFailure,
  errorInfoOf,
  errorInfosOf,
  errorToken,
  messageWithToken,
  VALIDATION_FAILURE_TYPE,
  violationsOf,
  type CarriesErrorInfo,
  type ErrorInfo,
  type ValidationFailureDetail,
} from "./error-info.js";

export {
  decodePlanRequirement,
  planRequirementOf,
  MAX_PLAN_REQUIREMENTS,
  PLAN_REQUIREMENT_TYPE,
  type PlanRequirementDetail,
} from "./plan-requirement.js";

export {
  publicWriteKey,
  publicWritePolicy,
  publicWriteProof,
  publicWriteProofDemand,
  type PublicWriteMethod,
  type PublicWritePolicyIndex,
} from "./public-write-core.js";

export {
  resourceExhaustedRetryAfter,
  retryAfter,
  retryAfterSeconds,
  withRetryAfter,
} from "./retry-after.js";

export {
  DEFAULT_LOCALE,
  LOCALE_ALIASES,
  LocalizeOptionsError,
  KEPT_LOCALES,
  PLATFORM_LOCALES,
  UI_LOCALES,
  canonicalTag,
  errorArgs,
  loadErrorCatalog,
  localize,
  negotiateLocale,
  pickContentLocale,
  registerErrorCatalogs,
  type ErrorArgValue,
  type ErrorCatalogLoader,
  type ErrorArgs,
  type Localizable,
  type ProblemJson,
  type ValidationFailure,
  type Violation,
} from "./error-localization.js";

export * as i18n from "./error-localization.js";

export {
  MAX_CONNECT_GET_URL_BYTES,
  MAX_PRIVATE_CACHE_TTL_SECONDS,
  MAX_PUBLIC_READ_AGE_SECONDS,
  eligibleBrowserReadPolicy,
  eligiblePublicReadPolicy,
  indexGeneratedPolicy,
  parseMethodPolicy,
  publicLaneUrl,
  type GeneratedBrowserCachePolicy,
  type GeneratedPublicReadPolicy,
  type GeneratedMethodPolicy,
  type GeneratedMethodPolicyDocument,
  type SdkTransportProfile,
} from "./policy.js";

export {
  MAX_RETRY_ATTEMPTS,
  MAX_THROTTLE_WAIT_MS,
  RateLimitedError,
  RetryThrottle,
  connectionFailureAsUnavailable,
  isConnectionWriteFailure,
  isNotDelivered,
  isReplayableTransportFailure,
  isRetryableMethod,
  isUnpromptedRetryable,
  makeConnectionFailureNormalizer,
  makeRetryInterceptor,
  markNotDelivered,
  markResetBeforeResponse,
  isResetBeforeResponse,
  rpcIdentity,
  serverPushbackMs,
  type RetryEvent,
  type RetryInterceptorOptions,
  type RetryThrottleOptions,
} from "./retry.js";

export { scopedCallOptions } from "./scoped.js";

export {
  IF_MATCH_ANY,
  isPreconditionedMethod,
  makePreconditionInterceptor,
  type PreconditionInterceptorOptions,
} from "./precondition.js";

export { CSRF_HEADER, csrfReplayToken } from "./csrf.js";

export {
  RotationMachine,
  declaresStreamControl,
  rotatingStream,
  type ControlSignal,
  type FallbackReason,
  type OpenCall,
  type RotatingStreamOptions,
  type RotationAction,
  type RotationFrame,
  type StreamRole,
} from "./stream-rotation.js";

export {
  STREAM_KEEPALIVE_FIELD_NUMBER,
  STREAM_KEEPALIVE_HEADER,
  STREAM_KEEPALIVE_HEADER_VALUE,
  STREAM_KEEPALIVE_INTERVAL,
  STREAM_KEEPALIVE_PAYLOAD,
  isKeepaliveMessage,
  isKeepalivePayload,
  makeStreamKeepaliveInterceptor,
} from "./stream-keepalive.js";

export { RevisionCache } from "./revision-cache.js";
export { PageError, PagingPolicyError, isCursorRejected, listCall, mapListCall, pages, items, pagedClient,
  type Page, type PageOptions, type Total, type PageErrorKind, type PagedList, type ListCall,
  type ListConfig, type PageFetch, type PagedClient } from "./page.js";
export { type GeneratedPagingPolicy, type GeneratedBatchPolicy } from "./policy.js";
export * from "./fields.js";
export { createPlatformClient, anonymousSession, type PlatformClient, type SessionSource, type SessionSnapshot } from "./platform-client.js";
export * from "./batch.js";
export { localeInterceptor, setLocaleSource, type LocaleSource } from "./locale.js";
export { TotalSchema, Total_Kind, type Total as TotalMessage } from "./generated/bones/v1/pagination_pb.js";
