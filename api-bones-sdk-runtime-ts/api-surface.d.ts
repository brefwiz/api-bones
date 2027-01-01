// SPDX-License-Identifier: MIT
// ===== ./browser.d.ts =====
export * from "./index.js";
// ===== ./call-error.d.ts =====
import { type CallError } from "./generated/bones/sdk/v1/boundary_pb.js";
import { BonesError, PageError } from "./errors.js";
/**
 * The error a decoded `bones.sdk.v1.CallError` stands for: a {@link PageError}
 * when it names a page failure, else a {@link BonesError}. An argument that
 * names no member of its oneof is dropped and the error kept; a page failure
 * of an unknown kind is read as a failed call (`rpc`).
 */
export declare function errorOf(message: CallError): BonesError | PageError;
/**
 * The `bones.sdk.v1.CallError` that states `error` to the core: its `call`,
 * with the arguments, violations and wait that an error built in TypeScript
 * holds beside it. The page failure and the socket facts are left out. A plan
 * requirement that could not be read is stated as an unreadable one, so the
 * refusal stays one that no wait cures.
 */
export declare function callErrorOf(error: BonesError): CallError;
/**
 * The error a caller sees for what a Rust export rejected with. The core
 * rejects with `bones.sdk.v1.CallError` bytes only: those are revived into
 * their error class, and anything else (a host failure, an abort) is given
 * back unchanged.
 */
export declare function mapCallError(rejection: unknown): unknown;
// ===== ./codec.d.ts =====
import { type DescMessage, type MessageShape } from "@bufbuild/protobuf";
import { BonesError } from "./errors.js";
import type { Page } from "./list-call.js";
/** One result of a batch chunk, in request order. */
export type BatchItem<T> = {
    readonly ok: T;
} | {
    readonly error: BonesError;
};
/**
 * The page a handle delivered: the bytes of a `bones.sdk.v1.Page`, each of its
 * items decoded by the item message's schema.
 */
export declare function decodePage<Desc extends DescMessage>(delivered: Uint8Array, schema: Desc): Page<MessageShape<Desc>>;
/**
 * The chunk a handle delivered: the bytes of a `bones.sdk.v1.BatchChunk`, one
 * outcome per requested id in request order, each item decoded by the item
 * message's schema. An outcome that names neither an item nor an error is
 * reported as a failed precondition of that id.
 */
export declare function decodeBatchChunk<Desc extends DescMessage>(bytes: Uint8Array, schema: Desc): BatchItem<MessageShape<Desc>>[];
// ===== ./cookie-jar.d.ts =====
import type { SdkCookieJar } from "./session.js";
/** A holder whose inspection and serialisation show no value. */
export declare function cookieJar(pageOrigin?: string): SdkCookieJar;
// ===== ./errors.d.ts =====
import { type CallError, type WireFacts_CertificateFault, type WireFacts_ErrorCode } from "./generated/bones/sdk/v1/boundary_pb.js";
/** One typed argument of an error message, as the wrapper revives it. */
export type ErrorArg = string | bigint | number | Date;
/** One field violation of a refused request. */
export interface Violation {
    /** The JSON Pointer (RFC 6901) to the offending field; empty for the request as a whole. */
    readonly field: string;
    /** The diagnostic text, for logs. Clients render `formatError` instead. */
    readonly message: string;
    /** The machine-readable rule that failed, such as `min_length`; empty when it names none. */
    readonly rule: string;
    /** The arguments of the message for `rule`, keyed by placeholder name. */
    readonly args: Readonly<Record<string, ErrorArg>>;
}
/** How far an attempt got on its connection; `reused_*` rode a connection that already existed. */
export type WireStage = "dns" | "tcp_connect" | "tls_handshake" | "before_request_write" | "after_request_write" | "after_response_head" | "reused_before_request_write" | "reused_after_request_write" | "reused_after_response_head";
/** The closed vocabulary the Rust core names a socket failure with. */
export type WireErrorCode = Lowercase<Exclude<keyof typeof WireFacts_ErrorCode, "UNSPECIFIED">>;
/** Why a certificate was refused, as the Rust core names it. */
export type CertificateFault = Lowercase<Exclude<keyof typeof WireFacts_CertificateFault, "UNSPECIFIED">>;
/** The client certificate a handshake sent. */
export interface PresentedIdentity {
    /** The `spiffe://` URI SAN of the leaf; absent when it names none. */
    readonly spiffeId?: string;
    /** SHA-256 of the leaf DER, 64 lower-case hex characters. */
    readonly leafSha256: string;
    readonly notAfter: Date;
}
/** A response header naming a hop on the path. */
export interface HopHeader {
    readonly name: string;
    readonly value: string;
}
/**
 * The socket facts of a failed call. Only the Node transport states them: a
 * browser's `fetch` exposes no socket, so there they are present only for a
 * non-Connect HTTP 5xx.
 */
export interface WireFacts {
    /** An IP literal without brackets; present exactly with `remotePort`. */
    readonly remoteAddress?: string;
    readonly remotePort?: number;
    readonly stage: WireStage;
    readonly tlsVersion?: "TLSv1.2" | "TLSv1.3";
    readonly alpn?: string;
    /** The connection's cumulative total when the call failed. */
    readonly bytesWritten?: number;
    /** The connection's cumulative total when the call failed. */
    readonly bytesRead?: number;
    readonly errorCode: WireErrorCode;
    readonly presented?: PresentedIdentity;
    /** Present only when `errorCode` is `certificate_refused`. */
    readonly certificate?: CertificateFault;
    /** The hop headers of a non-Connect HTTP 5xx; absent for any other failure. */
    readonly hopHeaders?: readonly HopHeader[];
}
/** The log line of `facts`, byte-identical to the Rust `Display` of the same facts. */
export declare function wireFactsLine(facts: WireFacts): string;
/** The fields the Rust core reports for a failed call. */
export interface BonesErrorInit {
    /** The emitted error code, such as `GRANT_MISSING`. */
    readonly code: string;
    /** The emitting deployable. */
    readonly emitter: string;
    /** The platform `ErrorCode` the Rust core maps the refusal to, such as `FORBIDDEN`. */
    readonly platform: string;
    /** The Connect code of the refusal, in its lower-case wire form. */
    readonly connectCode: string;
    /** The message arguments, keyed by placeholder name. */
    readonly args?: Readonly<Record<string, ErrorArg>>;
    /** The diagnostic text, for logs. Clients render {@link formatError} instead. */
    readonly message: string;
    /**
     * The whole milliseconds a `resource_exhausted` refusal named in its
     * `retry-after`; absent when it named none.
     */
    readonly retryAfterMs?: number;
    /** The field violations the refusal carried, in detail order. */
    readonly violations?: readonly Violation[];
    /** The socket facts of the failed attempt; absent when none were recorded. */
    readonly wire?: WireFacts;
    /** The `bones.sdk.v1.CallError` the core failed with; absent for an error built in TypeScript. */
    readonly call?: CallError;
}
/** A failed call. A generated wrapper extends it once per service. */
export declare class BonesError extends Error {
    #private;
    name: string;
    readonly code: string;
    readonly emitter: string;
    readonly platform: string;
    readonly connectCode: string;
    readonly args: Readonly<Record<string, ErrorArg>>;
    /** The wait the refusal named, in milliseconds; `null` when it named none. */
    readonly retryAfterMs: number | null;
    /** The field violations the refusal carried, in detail order; empty when it carried none. */
    readonly violations: readonly Violation[];
    /** The socket facts of the failed attempt; absent when none were recorded. */
    readonly wire?: WireFacts;
    /**
     * The `bones.sdk.v1.CallError` this error stands for, as the library's error
     * readers take it; an error built in TypeScript holds its identity and
     * message alone. Not enumerable: its 64-bit members are `bigint`, which
     * `JSON.stringify` refuses.
     */
    readonly call: CallError;
    constructor(init: BonesErrorInit);
    /**
     * Whether the same call may be made again: the server was unavailable or
     * throttling. A `resource_exhausted` refusal waits {@link retryAfterMs} first.
     * A refusal carrying a `PlanRequirement`, readable or not, is never
     * retryable: waiting does not change the plan.
     */
    get retryable(): boolean;
}
/** Why a page of a list could not be delivered. */
export type PageErrorKind = "cursor_invalid" | "cursor_expired" | "cursor_query_mismatch" | "rpc";
/** The page-level detail the Rust core attaches to a list failure. */
export interface PageDetail {
    readonly kind: PageErrorKind;
    readonly deliveredPages: number;
    readonly deliveredItems: number;
}
/** A list failed part-way: what was delivered before it, and why it stopped. */
export declare class PageError extends BonesError {
    name: string;
    readonly kind: PageErrorKind;
    readonly deliveredPages: number;
    readonly deliveredItems: number;
    constructor(init: BonesErrorInit, page: PageDetail);
}
/** Whether the server refused the list's position rather than the call itself. */
export declare function isCursorRejected(error: unknown): boolean;
// ===== ./format-error.d.ts =====
import type { BonesError, Violation } from "./errors.js";
/** What {@link FormatErrorBinding.resolve_error} answers: the patterns of the first catalog key that resolves, in the locale Rust negotiated. */
export interface Resolved {
    readonly tag: string;
    /** The locale whose number, date and time data formats the patterns. */
    readonly formatTag: string;
    /** The locale whose plural rules select the patterns' branches. */
    readonly pluralTag: string;
    readonly titlePattern: string;
    readonly hintPattern?: string;
    readonly args: Readonly<Record<string, unknown>>;
}
/** The identity fields of a refusal or of one of its violations, the only input that crosses the binding. */
export interface ResolveInput {
    readonly code: string;
    readonly emitter: string;
    readonly platform: string;
    readonly args: Readonly<Record<string, unknown>>;
    /** Present exactly for a violation: the rule that failed, empty when it names none. */
    readonly rule?: string;
}
/** The wasm export {@link makeErrorFormatter} binds to. It throws the string `locale_not_loaded` when the negotiated locale's chunk is not registered. */
export interface FormatErrorBinding {
    resolve_error(error: ResolveInput, locale: string): Resolved;
}
/** What {@link formatError} reads of an error, or one violation of it. */
export type FormattableError = Pick<BonesError, "emitter" | "code" | "platform" | "args"> | Violation;
/** What a caller may pin when formatting. */
export interface FormatErrorOptions {
    /** The IANA time zone dates and times render in. Defaults to `UTC`. */
    readonly timeZone?: string;
}
/** The option or the locale state refuses the call: an unknown time zone, or a locale whose catalog chunk is not loaded. */
export declare class FormatErrorOptionError extends Error {
    name: string;
    readonly rule: "unknown_time_zone" | "locale_not_loaded";
    constructor(rule?: "unknown_time_zone" | "locale_not_loaded");
}
/** A formatted error: the text and, when its catalog has one, the longer hint. */
export interface FormattedError {
    readonly text: string;
    readonly hint?: string;
}
/**
 * Binds `formatError` to a package's wasm module. Rust negotiates the locale, walks the key chain and checks the arguments; this only formats the patterns it answers with `formatMessage`. No locale rule, key chain or catalog text lives here.
 */
export declare function makeErrorFormatter(binding: FormatErrorBinding): (error: FormattableError, locale: string, options?: FormatErrorOptions) => FormattedError;
// ===== ./generated/bones/sdk/v1/boundary_pb.d.ts =====
import type { GenEnum, GenFile, GenMessage } from "@bufbuild/protobuf/codegenv2";
import type { ErrorArg, ErrorInfo, ValidationFailure } from "../../v1/errors_pb.js";
import type { Total } from "../../v1/pagination_pb.js";
import type { PlanRequirement } from "../../v1/plan_requirement_pb.js";
import type { Duration, Timestamp } from "@bufbuild/protobuf/wkt";
import type { Message } from "@bufbuild/protobuf";
/**
 * Describes the file bones/sdk/v1/boundary.proto.
 */
export declare const file_bones_sdk_v1_boundary: GenFile;
/**
 * A failed call. It is the only value an export rejects with, and the only
 * failure a handle delivers.
 *
 * @generated from message bones.sdk.v1.CallError
 */
export type CallError = Message<"bones.sdk.v1.CallError"> & {
    /**
     * The emitted error code, such as GRANT_MISSING; the platform code when the
     * server named none.
     *
     * @generated from field: string code = 1;
     */
    code: string;
    /**
     * The emitting deployable; empty when the server stamped none.
     *
     * @generated from field: string emitter = 2;
     */
    emitter: string;
    /**
     * The platform ErrorCode, such as FORBIDDEN.
     *
     * @generated from field: string platform = 3;
     */
    platform: string;
    /**
     * The Connect code of the refusal, as its wire name (`invalid_argument`).
     *
     * @generated from field: string connect_code = 4;
     */
    connectCode: string;
    /**
     * The diagnostic text, for logs.
     *
     * @generated from field: string message = 5;
     */
    message: string;
    /**
     * The message arguments, keyed by placeholder name.
     *
     * @generated from field: map<string, bones.v1.ErrorArg> args = 6;
     */
    args: {
        [key: string]: ErrorArg;
    };
    /**
     * Present only when a list failed.
     *
     * @generated from field: bones.sdk.v1.PageFailure page = 7;
     */
    page?: PageFailure | undefined;
    /**
     * The wait a resource_exhausted refusal named in its retry-after.
     *
     * @generated from field: google.protobuf.Duration retry_after = 8;
     */
    retryAfter?: Duration | undefined;
    /**
     * The field violations a refusal carried, in detail order; empty when it
     * named none.
     *
     * @generated from field: repeated bones.v1.ValidationFailure violations = 9;
     */
    violations: ValidationFailure[];
    /**
     * The socket facts of the failed attempt; absent when none were recorded,
     * as for a server-answered error or a refusal made before any dial.
     *
     * @generated from field: bones.sdk.v1.WireFacts wire = 10;
     */
    wire?: WireFacts | undefined;
    /**
     * Every well-formed ErrorInfo among the first four details of that type, in
     * detail order; empty when the server named none. When non-empty, the first
     * one carries `code`, `emitter` and `args`.
     *
     * @generated from field: repeated bones.v1.ErrorInfo infos = 11;
     */
    infos: ErrorInfo[];
    /**
     * The first well-formed PlanRequirement a refusal carried; empty, its kind
     * unspecified, when none it carried is readable, and absent when it carried
     * none. A refusal setting this field is never retryable, and a reader takes
     * an empty one as no requirement.
     *
     * @generated from field: bones.v1.PlanRequirement plan_requirement = 12;
     */
    planRequirement?: PlanRequirement | undefined;
};
/**
 * Describes the message bones.sdk.v1.CallError.
 * Use `create(CallErrorSchema)` to create a new message.
 */
export declare const CallErrorSchema: GenMessage<CallError>;
/**
 * The socket facts of one failed attempt.
 *
 * @generated from message bones.sdk.v1.WireFacts
 */
export type WireFacts = Message<"bones.sdk.v1.WireFacts"> & {
    /**
     * The peer's IP literal, without brackets; set together with remote_port.
     *
     * @generated from field: optional string remote_address = 1;
     */
    remoteAddress?: string | undefined;
    /**
     * @generated from field: optional uint32 remote_port = 2;
     */
    remotePort?: number | undefined;
    /**
     * @generated from field: bones.sdk.v1.WireFacts.Stage stage = 3;
     */
    stage: WireFacts_Stage;
    /**
     * `TLSv1.2` or `TLSv1.3`, once the handshake completed.
     *
     * @generated from field: optional string tls_version = 4;
     */
    tlsVersion?: string | undefined;
    /**
     * The negotiated ALPN protocol.
     *
     * @generated from field: optional string alpn = 5;
     */
    alpn?: string | undefined;
    /**
     * The connection socket's cumulative totals at the failure, once connected.
     *
     * @generated from field: optional uint64 bytes_written = 6;
     */
    bytesWritten?: bigint | undefined;
    /**
     * @generated from field: optional uint64 bytes_read = 7;
     */
    bytesRead?: bigint | undefined;
    /**
     * What failed.
     *
     * @generated from field: bones.sdk.v1.WireFacts.ErrorCode error_code = 8;
     */
    errorCode: WireFacts_ErrorCode;
    /**
     * The client certificate the handshake sent.
     *
     * @generated from field: bones.sdk.v1.PresentedIdentity presented = 9;
     */
    presented?: PresentedIdentity | undefined;
    /**
     * Set only when error_code is CERTIFICATE_REFUSED.
     *
     * @generated from field: bones.sdk.v1.WireFacts.CertificateFault certificate = 10;
     */
    certificate: WireFacts_CertificateFault;
    /**
     * The hop headers of a non-Connect HTTP 5xx; empty for any other failure.
     *
     * @generated from field: repeated bones.sdk.v1.HopHeader hop_headers = 11;
     */
    hopHeaders: HopHeader[];
};
/**
 * Describes the message bones.sdk.v1.WireFacts.
 * Use `create(WireFactsSchema)` to create a new message.
 */
export declare const WireFactsSchema: GenMessage<WireFacts>;
/**
 * How far the attempt got. REUSED: the connection existed before it.
 *
 * @generated from enum bones.sdk.v1.WireFacts.Stage
 */
export declare enum WireFacts_Stage {
    /**
     * @generated from enum value: STAGE_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * @generated from enum value: STAGE_DNS = 1;
     */
    DNS = 1,
    /**
     * @generated from enum value: STAGE_TCP_CONNECT = 2;
     */
    TCP_CONNECT = 2,
    /**
     * @generated from enum value: STAGE_TLS_HANDSHAKE = 3;
     */
    TLS_HANDSHAKE = 3,
    /**
     * @generated from enum value: STAGE_BEFORE_REQUEST_WRITE = 4;
     */
    BEFORE_REQUEST_WRITE = 4,
    /**
     * @generated from enum value: STAGE_AFTER_REQUEST_WRITE = 5;
     */
    AFTER_REQUEST_WRITE = 5,
    /**
     * @generated from enum value: STAGE_AFTER_RESPONSE_HEAD = 6;
     */
    AFTER_RESPONSE_HEAD = 6,
    /**
     * @generated from enum value: STAGE_REUSED_BEFORE_REQUEST_WRITE = 7;
     */
    REUSED_BEFORE_REQUEST_WRITE = 7,
    /**
     * @generated from enum value: STAGE_REUSED_AFTER_REQUEST_WRITE = 8;
     */
    REUSED_AFTER_REQUEST_WRITE = 8,
    /**
     * @generated from enum value: STAGE_REUSED_AFTER_RESPONSE_HEAD = 9;
     */
    REUSED_AFTER_RESPONSE_HEAD = 9
}
/**
 * Describes the enum bones.sdk.v1.WireFacts.Stage.
 */
export declare const WireFacts_StageSchema: GenEnum<WireFacts_Stage>;
/**
 * @generated from enum bones.sdk.v1.WireFacts.ErrorCode
 */
export declare enum WireFacts_ErrorCode {
    /**
     * @generated from enum value: ERROR_CODE_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * @generated from enum value: ERROR_CODE_CONNECTION_RESET = 1;
     */
    CONNECTION_RESET = 1,
    /**
     * @generated from enum value: ERROR_CODE_CONNECTION_REFUSED = 2;
     */
    CONNECTION_REFUSED = 2,
    /**
     * @generated from enum value: ERROR_CODE_CONNECTION_ABORTED = 3;
     */
    CONNECTION_ABORTED = 3,
    /**
     * @generated from enum value: ERROR_CODE_BROKEN_PIPE = 4;
     */
    BROKEN_PIPE = 4,
    /**
     * @generated from enum value: ERROR_CODE_TIMED_OUT = 5;
     */
    TIMED_OUT = 5,
    /**
     * @generated from enum value: ERROR_CODE_UNEXPECTED_EOF = 6;
     */
    UNEXPECTED_EOF = 6,
    /**
     * @generated from enum value: ERROR_CODE_HOST_UNREACHABLE = 7;
     */
    HOST_UNREACHABLE = 7,
    /**
     * @generated from enum value: ERROR_CODE_NETWORK_UNREACHABLE = 8;
     */
    NETWORK_UNREACHABLE = 8,
    /**
     * @generated from enum value: ERROR_CODE_ADDRESS_UNAVAILABLE = 9;
     */
    ADDRESS_UNAVAILABLE = 9,
    /**
     * @generated from enum value: ERROR_CODE_DNS_FAILED = 10;
     */
    DNS_FAILED = 10,
    /**
     * @generated from enum value: ERROR_CODE_TLS_ALERT = 11;
     */
    TLS_ALERT = 11,
    /**
     * @generated from enum value: ERROR_CODE_CERTIFICATE_REFUSED = 12;
     */
    CERTIFICATE_REFUSED = 12,
    /**
     * @generated from enum value: ERROR_CODE_CANCELED = 13;
     */
    CANCELED = 13,
    /**
     * @generated from enum value: ERROR_CODE_H2_NO_ERROR = 14;
     */
    H2_NO_ERROR = 14,
    /**
     * @generated from enum value: ERROR_CODE_H2_PROTOCOL_ERROR = 15;
     */
    H2_PROTOCOL_ERROR = 15,
    /**
     * @generated from enum value: ERROR_CODE_H2_INTERNAL_ERROR = 16;
     */
    H2_INTERNAL_ERROR = 16,
    /**
     * @generated from enum value: ERROR_CODE_H2_FLOW_CONTROL_ERROR = 17;
     */
    H2_FLOW_CONTROL_ERROR = 17,
    /**
     * @generated from enum value: ERROR_CODE_H2_SETTINGS_TIMEOUT = 18;
     */
    H2_SETTINGS_TIMEOUT = 18,
    /**
     * @generated from enum value: ERROR_CODE_H2_STREAM_CLOSED = 19;
     */
    H2_STREAM_CLOSED = 19,
    /**
     * @generated from enum value: ERROR_CODE_H2_FRAME_SIZE_ERROR = 20;
     */
    H2_FRAME_SIZE_ERROR = 20,
    /**
     * @generated from enum value: ERROR_CODE_H2_REFUSED_STREAM = 21;
     */
    H2_REFUSED_STREAM = 21,
    /**
     * @generated from enum value: ERROR_CODE_H2_CANCEL = 22;
     */
    H2_CANCEL = 22,
    /**
     * @generated from enum value: ERROR_CODE_H2_COMPRESSION_ERROR = 23;
     */
    H2_COMPRESSION_ERROR = 23,
    /**
     * @generated from enum value: ERROR_CODE_H2_CONNECT_ERROR = 24;
     */
    H2_CONNECT_ERROR = 24,
    /**
     * @generated from enum value: ERROR_CODE_H2_ENHANCE_YOUR_CALM = 25;
     */
    H2_ENHANCE_YOUR_CALM = 25,
    /**
     * @generated from enum value: ERROR_CODE_H2_INADEQUATE_SECURITY = 26;
     */
    H2_INADEQUATE_SECURITY = 26,
    /**
     * @generated from enum value: ERROR_CODE_H2_HTTP_1_1_REQUIRED = 27;
     */
    H2_HTTP_1_1_REQUIRED = 27,
    /**
     * @generated from enum value: ERROR_CODE_OTHER = 28;
     */
    OTHER = 28
}
/**
 * Describes the enum bones.sdk.v1.WireFacts.ErrorCode.
 */
export declare const WireFacts_ErrorCodeSchema: GenEnum<WireFacts_ErrorCode>;
/**
 * Why a certificate was refused.
 *
 * @generated from enum bones.sdk.v1.WireFacts.CertificateFault
 */
export declare enum WireFacts_CertificateFault {
    /**
     * @generated from enum value: CERTIFICATE_FAULT_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * @generated from enum value: CERTIFICATE_FAULT_UNKNOWN_ISSUER = 1;
     */
    UNKNOWN_ISSUER = 1,
    /**
     * @generated from enum value: CERTIFICATE_FAULT_EXPIRED = 2;
     */
    EXPIRED = 2,
    /**
     * @generated from enum value: CERTIFICATE_FAULT_NOT_YET_VALID = 3;
     */
    NOT_YET_VALID = 3,
    /**
     * @generated from enum value: CERTIFICATE_FAULT_NOT_VALID_FOR_NAME = 4;
     */
    NOT_VALID_FOR_NAME = 4,
    /**
     * @generated from enum value: CERTIFICATE_FAULT_REVOKED = 5;
     */
    REVOKED = 5,
    /**
     * @generated from enum value: CERTIFICATE_FAULT_BAD_SIGNATURE = 6;
     */
    BAD_SIGNATURE = 6,
    /**
     * @generated from enum value: CERTIFICATE_FAULT_INVALID_PURPOSE = 7;
     */
    INVALID_PURPOSE = 7,
    /**
     * @generated from enum value: CERTIFICATE_FAULT_OTHER = 8;
     */
    OTHER = 8
}
/**
 * Describes the enum bones.sdk.v1.WireFacts.CertificateFault.
 */
export declare const WireFacts_CertificateFaultSchema: GenEnum<WireFacts_CertificateFault>;
/**
 * A response header naming a hop on the path.
 *
 * @generated from message bones.sdk.v1.HopHeader
 */
export type HopHeader = Message<"bones.sdk.v1.HopHeader"> & {
    /**
     * @generated from field: string name = 1;
     */
    name: string;
    /**
     * @generated from field: string value = 2;
     */
    value: string;
};
/**
 * Describes the message bones.sdk.v1.HopHeader.
 * Use `create(HopHeaderSchema)` to create a new message.
 */
export declare const HopHeaderSchema: GenMessage<HopHeader>;
/**
 * @generated from message bones.sdk.v1.PresentedIdentity
 */
export type PresentedIdentity = Message<"bones.sdk.v1.PresentedIdentity"> & {
    /**
     * The leaf's `spiffe://` URI subjectAltName.
     *
     * @generated from field: optional string spiffe_id = 1;
     */
    spiffeId?: string | undefined;
    /**
     * SHA-256 of the leaf DER, 64 lowercase hex characters.
     *
     * @generated from field: string leaf_sha256 = 2;
     */
    leafSha256: string;
    /**
     * When the leaf expires.
     *
     * @generated from field: google.protobuf.Timestamp not_after = 3;
     */
    notAfter?: Timestamp | undefined;
};
/**
 * Describes the message bones.sdk.v1.PresentedIdentity.
 * Use `create(PresentedIdentitySchema)` to create a new message.
 */
export declare const PresentedIdentitySchema: GenMessage<PresentedIdentity>;
/**
 * What a list had delivered when it failed, and why it stopped.
 *
 * @generated from message bones.sdk.v1.PageFailure
 */
export type PageFailure = Message<"bones.sdk.v1.PageFailure"> & {
    /**
     * @generated from field: bones.sdk.v1.PageFailure.Kind kind = 1;
     */
    kind: PageFailure_Kind;
    /**
     * Pages handed over before the failure.
     *
     * @generated from field: uint32 delivered_pages = 2;
     */
    deliveredPages: number;
    /**
     * Items handed over before the failure.
     *
     * @generated from field: uint64 delivered_items = 3;
     */
    deliveredItems: bigint;
};
/**
 * Describes the message bones.sdk.v1.PageFailure.
 * Use `create(PageFailureSchema)` to create a new message.
 */
export declare const PageFailureSchema: GenMessage<PageFailure>;
/**
 * @generated from enum bones.sdk.v1.PageFailure.Kind
 */
export declare enum PageFailure_Kind {
    /**
     * @generated from enum value: KIND_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * @generated from enum value: KIND_CURSOR_INVALID = 1;
     */
    CURSOR_INVALID = 1,
    /**
     * @generated from enum value: KIND_CURSOR_EXPIRED = 2;
     */
    CURSOR_EXPIRED = 2,
    /**
     * @generated from enum value: KIND_CURSOR_QUERY_MISMATCH = 3;
     */
    CURSOR_QUERY_MISMATCH = 3,
    /**
     * @generated from enum value: KIND_RPC = 4;
     */
    RPC = 4
}
/**
 * Describes the enum bones.sdk.v1.PageFailure.Kind.
 */
export declare const PageFailure_KindSchema: GenEnum<PageFailure_Kind>;
/**
 * One page of a list. Each item is the encoded item message; a repeated bytes
 * field of encoded messages is byte-identical on the wire to a repeated field
 * of that message, so a host decodes each item by its schema.
 *
 * @generated from message bones.sdk.v1.Page
 */
export type Page = Message<"bones.sdk.v1.Page"> & {
    /**
     * @generated from field: repeated bytes items = 1;
     */
    items: Uint8Array[];
    /**
     * @generated from field: string revision = 2;
     */
    revision: string;
    /**
     * True when the page was served from the revision cache.
     *
     * @generated from field: bool from_cache = 3;
     */
    fromCache: boolean;
    /**
     * @generated from field: bool has_next = 4;
     */
    hasNext: boolean;
    /**
     * @generated from field: bones.v1.Total total = 5;
     */
    total?: Total | undefined;
};
/**
 * Describes the message bones.sdk.v1.Page.
 * Use `create(PageSchema)` to create a new message.
 */
export declare const PageSchema: GenMessage<Page>;
/**
 * One chunk of a batch: one outcome per requested id, in request order.
 *
 * @generated from message bones.sdk.v1.BatchChunk
 */
export type BatchChunk = Message<"bones.sdk.v1.BatchChunk"> & {
    /**
     * @generated from field: repeated bones.sdk.v1.BatchResult results = 1;
     */
    results: BatchResult[];
};
/**
 * Describes the message bones.sdk.v1.BatchChunk.
 * Use `create(BatchChunkSchema)` to create a new message.
 */
export declare const BatchChunkSchema: GenMessage<BatchChunk>;
/**
 * @generated from message bones.sdk.v1.BatchResult
 */
export type BatchResult = Message<"bones.sdk.v1.BatchResult"> & {
    /**
     * @generated from oneof bones.sdk.v1.BatchResult.outcome
     */
    outcome: {
        /**
         * The encoded item message.
         *
         * @generated from field: bytes item = 1;
         */
        value: Uint8Array;
        case: "item";
    } | {
        /**
         * @generated from field: bones.sdk.v1.CallError error = 2;
         */
        value: CallError;
        case: "error";
    } | {
        case: undefined;
        value?: undefined;
    };
};
/**
 * Describes the message bones.sdk.v1.BatchResult.
 * Use `create(BatchResultSchema)` to create a new message.
 */
export declare const BatchResultSchema: GenMessage<BatchResult>;
/**
 * The caller's credential, read by the core before every send.
 *
 * @generated from message bones.sdk.v1.Credential
 */
export type Credential = Message<"bones.sdk.v1.Credential"> & {
    /**
     * @generated from field: string subject = 1;
     */
    subject: string;
    /**
     * @generated from field: string org = 2;
     */
    org: string;
    /**
     * The headers that carry it: authorization, brefwiz-relayed-credential.
     *
     * @generated from field: map<string, string> headers = 3;
     */
    headers: {
        [key: string]: string;
    };
};
/**
 * Describes the message bones.sdk.v1.Credential.
 * Use `create(CredentialSchema)` to create a new message.
 */
export declare const CredentialSchema: GenMessage<Credential>;
/**
 * What a host answers when the core asks for its credential.
 *
 * @generated from message bones.sdk.v1.CredentialAnswer
 */
export type CredentialAnswer = Message<"bones.sdk.v1.CredentialAnswer"> & {
    /**
     * @generated from oneof bones.sdk.v1.CredentialAnswer.answer
     */
    answer: {
        /**
         * @generated from field: bones.sdk.v1.Credential credential = 1;
         */
        value: Credential;
        case: "credential";
    } | {
        /**
         * The refusal the host's credential source means its caller to see. The
         * call ends with it: nothing is sent, nothing is retried or renewed.
         * `page` and `wire` are not read; a `connect_code` that is absent or
         * unknown is a refusal of the answer itself. A core that does not know
         * this arm refuses the call.
         *
         * @generated from field: bones.sdk.v1.CallError refusal = 3;
         */
        value: CallError;
        case: "refusal";
    } | {
        case: undefined;
        value?: undefined;
    };
};
/**
 * Describes the message bones.sdk.v1.CredentialAnswer.
 * Use `create(CredentialAnswerSchema)` to create a new message.
 */
export declare const CredentialAnswerSchema: GenMessage<CredentialAnswer>;
/**
 * What a host answers when the core asks which peers its credential names:
 * `declared` tells a set, empty included, from a credential that names none.
 *
 * @generated from message bones.sdk.v1.CredentialPeers
 */
export type CredentialPeers = Message<"bones.sdk.v1.CredentialPeers"> & {
    /**
     * @generated from field: bool declared = 1;
     */
    declared: boolean;
    /**
     * @generated from field: repeated string spiffe_ids = 2;
     */
    spiffeIds: string[];
};
/**
 * Describes the message bones.sdk.v1.CredentialPeers.
 * Use `create(CredentialPeersSchema)` to create a new message.
 */
export declare const CredentialPeersSchema: GenMessage<CredentialPeers>;
/**
 * What the core reports when it opens a span.
 *
 * @generated from message bones.sdk.v1.SpanStart
 */
export type SpanStart = Message<"bones.sdk.v1.SpanStart"> & {
    /**
     * `<package.Service>/<Method>` for an RPC, a descriptive name otherwise.
     *
     * @generated from field: string name = 1;
     */
    name: string;
    /**
     * @generated from field: google.protobuf.Timestamp start_time = 2;
     */
    startTime?: Timestamp | undefined;
    /**
     * @generated from field: bones.sdk.v1.SpanStart.Kind kind = 3;
     */
    kind: SpanStart_Kind;
    /**
     * The parent's traceparent; absent for a new root.
     *
     * @generated from field: optional string parent = 4;
     */
    parent?: string | undefined;
    /**
     * The parent's tracestate.
     *
     * @generated from field: optional string tracestate = 5;
     */
    tracestate?: string | undefined;
    /**
     * @generated from field: map<string, bones.sdk.v1.AttributeValue> attributes = 6;
     */
    attributes: {
        [key: string]: AttributeValue;
    };
};
/**
 * Describes the message bones.sdk.v1.SpanStart.
 * Use `create(SpanStartSchema)` to create a new message.
 */
export declare const SpanStartSchema: GenMessage<SpanStart>;
/**
 * @generated from enum bones.sdk.v1.SpanStart.Kind
 */
export declare enum SpanStart_Kind {
    /**
     * @generated from enum value: KIND_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * @generated from enum value: KIND_CLIENT = 1;
     */
    CLIENT = 1,
    /**
     * @generated from enum value: KIND_INTERNAL = 2;
     */
    INTERNAL = 2
}
/**
 * Describes the enum bones.sdk.v1.SpanStart.Kind.
 */
export declare const SpanStart_KindSchema: GenEnum<SpanStart_Kind>;
/**
 * What the host answers when a span starts.
 *
 * @generated from message bones.sdk.v1.SpanStarted
 */
export type SpanStarted = Message<"bones.sdk.v1.SpanStarted"> & {
    /**
     * @generated from field: string traceparent = 1;
     */
    traceparent: string;
    /**
     * False when the span is not recording: the core still sends the root
     * traceparent and ends the root, but makes no child start or end crossings
     * for the call.
     *
     * @generated from field: bool recording = 2;
     */
    recording: boolean;
};
/**
 * Describes the message bones.sdk.v1.SpanStarted.
 * Use `create(SpanStartedSchema)` to create a new message.
 */
export declare const SpanStartedSchema: GenMessage<SpanStarted>;
/**
 * What the core reports when it ends a span the sink started.
 *
 * @generated from message bones.sdk.v1.SpanEnd
 */
export type SpanEnd = Message<"bones.sdk.v1.SpanEnd"> & {
    /**
     * The value start returned.
     *
     * @generated from field: string traceparent = 1;
     */
    traceparent: string;
    /**
     * @generated from field: google.protobuf.Timestamp end_time = 2;
     */
    endTime?: Timestamp | undefined;
    /**
     * @generated from field: bones.sdk.v1.SpanEnd.Status status = 3;
     */
    status: SpanEnd_Status;
    /**
     * `<connectCode> <code>`, set when status is STATUS_ERROR.
     *
     * @generated from field: optional string error = 4;
     */
    error?: string | undefined;
    /**
     * Attributes known only at the end.
     *
     * @generated from field: map<string, bones.sdk.v1.AttributeValue> attributes = 5;
     */
    attributes: {
        [key: string]: AttributeValue;
    };
};
/**
 * Describes the message bones.sdk.v1.SpanEnd.
 * Use `create(SpanEndSchema)` to create a new message.
 */
export declare const SpanEndSchema: GenMessage<SpanEnd>;
/**
 * @generated from enum bones.sdk.v1.SpanEnd.Status
 */
export declare enum SpanEnd_Status {
    /**
     * @generated from enum value: STATUS_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * @generated from enum value: STATUS_OK = 1;
     */
    OK = 1,
    /**
     * @generated from enum value: STATUS_ERROR = 2;
     */
    ERROR = 2,
    /**
     * The work was abandoned or its outcome is not known.
     *
     * @generated from enum value: STATUS_UNSET = 3;
     */
    UNSET = 3
}
/**
 * Describes the enum bones.sdk.v1.SpanEnd.Status.
 */
export declare const SpanEnd_StatusSchema: GenEnum<SpanEnd_Status>;
/**
 * @generated from message bones.sdk.v1.AttributeValue
 */
export type AttributeValue = Message<"bones.sdk.v1.AttributeValue"> & {
    /**
     * @generated from oneof bones.sdk.v1.AttributeValue.value
     */
    value: {
        /**
         * @generated from field: string string = 1;
         */
        value: string;
        case: "string";
    } | {
        /**
         * @generated from field: int64 int64 = 2;
         */
        value: bigint;
        case: "int64";
    } | {
        /**
         * @generated from field: double double = 3;
         */
        value: number;
        case: "double";
    } | {
        /**
         * @generated from field: bool bool = 4;
         */
        value: boolean;
        case: "bool";
    } | {
        case: undefined;
        value?: undefined;
    };
};
/**
 * Describes the message bones.sdk.v1.AttributeValue.
 * Use `create(AttributeValueSchema)` to create a new message.
 */
export declare const AttributeValueSchema: GenMessage<AttributeValue>;
/**
 * The identity of a built core, and the boundary version it speaks.
 *
 * @generated from message bones.sdk.v1.BuildInfo
 */
export type BuildInfo = Message<"bones.sdk.v1.BuildInfo"> & {
    /**
     * @generated from field: string name = 1;
     */
    name: string;
    /**
     * @generated from field: string version = 2;
     */
    version: string;
    /**
     * The boundary version the core speaks; a wrapper stamped for another
     * version is refused with SDK_BOUNDARY_MISMATCH.
     *
     * @generated from field: uint32 boundary = 3;
     */
    boundary: number;
};
/**
 * Describes the message bones.sdk.v1.BuildInfo.
 * Use `create(BuildInfoSchema)` to create a new message.
 */
export declare const BuildInfoSchema: GenMessage<BuildInfo>;
/**
 * An error's message in a host's locale: the text, or the rule that refused to
 * produce one.
 *
 * @generated from message bones.sdk.v1.FormatResult
 */
export type FormatResult = Message<"bones.sdk.v1.FormatResult"> & {
    /**
     * @generated from oneof bones.sdk.v1.FormatResult.outcome
     */
    outcome: {
        /**
         * @generated from field: bones.sdk.v1.FormatResult.Formatted formatted = 1;
         */
        value: FormatResult_Formatted;
        case: "formatted";
    } | {
        /**
         * @generated from field: string refused_rule = 2;
         */
        value: string;
        case: "refusedRule";
    } | {
        case: undefined;
        value?: undefined;
    };
};
/**
 * Describes the message bones.sdk.v1.FormatResult.
 * Use `create(FormatResultSchema)` to create a new message.
 */
export declare const FormatResultSchema: GenMessage<FormatResult>;
/**
 * @generated from message bones.sdk.v1.FormatResult.Formatted
 */
export type FormatResult_Formatted = Message<"bones.sdk.v1.FormatResult.Formatted"> & {
    /**
     * @generated from field: string text = 1;
     */
    text: string;
    /**
     * @generated from field: optional string hint = 2;
     */
    hint?: string | undefined;
};
/**
 * Describes the message bones.sdk.v1.FormatResult.Formatted.
 * Use `create(FormatResult_FormattedSchema)` to create a new message.
 */
export declare const FormatResult_FormattedSchema: GenMessage<FormatResult_Formatted>;
/**
 * What one SDK instance broadcasts to the other instances of its service
 * origin, on the channel `brefwiz.api-bones/v1/<service origin>`.
 *
 * @generated from message bones.sdk.v1.HostSignal
 */
export type HostSignal = Message<"bones.sdk.v1.HostSignal"> & {
    /**
     * @generated from oneof bones.sdk.v1.HostSignal.signal
     */
    signal: {
        /**
         * @generated from field: bones.sdk.v1.HostSignal.SessionEnded session_ended = 1;
         */
        value: HostSignal_SessionEnded;
        case: "sessionEnded";
    } | {
        case: undefined;
        value?: undefined;
    };
};
/**
 * Describes the message bones.sdk.v1.HostSignal.
 * Use `create(HostSignalSchema)` to create a new message.
 */
export declare const HostSignalSchema: GenMessage<HostSignal>;
/**
 * @generated from message bones.sdk.v1.HostSignal.SessionEnded
 */
export type HostSignal_SessionEnded = Message<"bones.sdk.v1.HostSignal.SessionEnded"> & {
    /**
     * The origin's end-of-session counter. An instance applies an epoch only
     * when it is greater than the last one it applied.
     *
     * @generated from field: uint64 epoch = 1;
     */
    epoch: bigint;
};
/**
 * Describes the message bones.sdk.v1.HostSignal.SessionEnded.
 * Use `create(HostSignal_SessionEndedSchema)` to create a new message.
 */
export declare const HostSignal_SessionEndedSchema: GenMessage<HostSignal_SessionEnded>;
/**
 * The browser session a host that is not a browser holds for the core, as the
 * bytes the core reads and writes through the host's `cookieJar`. Every value
 * but a name and the origin is a credential.
 *
 * @generated from message bones.sdk.v1.CookieJarState
 */
export type CookieJarState = Message<"bones.sdk.v1.CookieJarState"> & {
    /**
     * The page origin of the session; empty until a client binds the jar.
     *
     * @generated from field: string origin = 1;
     */
    origin: string;
    /**
     * @generated from field: repeated bones.sdk.v1.CookieJarState.Cookie cookies = 2;
     */
    cookies: CookieJarState_Cookie[];
    /**
     * @generated from field: optional string csrf_token = 3;
     */
    csrfToken?: string | undefined;
};
/**
 * Describes the message bones.sdk.v1.CookieJarState.
 * Use `create(CookieJarStateSchema)` to create a new message.
 */
export declare const CookieJarStateSchema: GenMessage<CookieJarState>;
/**
 * @generated from message bones.sdk.v1.CookieJarState.Cookie
 */
export type CookieJarState_Cookie = Message<"bones.sdk.v1.CookieJarState.Cookie"> & {
    /**
     * @generated from field: string name = 1;
     */
    name: string;
    /**
     * @generated from field: string value = 2;
     */
    value: string;
};
/**
 * Describes the message bones.sdk.v1.CookieJarState.Cookie.
 * Use `create(CookieJarState_CookieSchema)` to create a new message.
 */
export declare const CookieJarState_CookieSchema: GenMessage<CookieJarState_Cookie>;
/**
 * What an export run as a command line tool writes and exits with.
 *
 * @generated from message bones.sdk.v1.BinOutcome
 */
export type BinOutcome = Message<"bones.sdk.v1.BinOutcome"> & {
    /**
     * @generated from field: string stdout = 1;
     */
    stdout: string;
    /**
     * @generated from field: string stderr = 2;
     */
    stderr: string;
    /**
     * @generated from field: int32 exit_code = 3;
     */
    exitCode: number;
};
/**
 * Describes the message bones.sdk.v1.BinOutcome.
 * Use `create(BinOutcomeSchema)` to create a new message.
 */
export declare const BinOutcomeSchema: GenMessage<BinOutcome>;
// ===== ./generated/bones/v1/annotations_pb.d.ts =====
import type { GenEnum, GenExtension, GenFile, GenMessage } from "@bufbuild/protobuf/codegenv2";
import type { EnumValueOptions, FieldOptions, MessageOptions, MethodOptions, ServiceOptions } from "@bufbuild/protobuf/wkt";
import type { Message } from "@bufbuild/protobuf";
/**
 * Describes the file bones/v1/annotations.proto.
 */
export declare const file_bones_v1_annotations: GenFile;
/**
 * A role a product asks the authority to create, locked, in every organization
 * that enables it, and to include in that organization's `admin`.
 *
 * @generated from message bones.v1.DefaultRole
 */
export type DefaultRole = Message<"bones.v1.DefaultRole"> & {
    /**
     * `<namespace>:<slug>`, the role's permanent name in every organization.
     *
     * @generated from field: string name = 1;
     */
    name: string;
    /**
     * What a person reads in place of `name`. `label.text` is mandatory.
     *
     * @generated from field: bones.v1.Label label = 2;
     */
    label?: Label | undefined;
    /**
     * Capabilities this contract provides, named exactly as `capability` or
     * `provided_capabilities` names them.
     *
     * @generated from field: repeated string groups = 3;
     */
    groups: string[];
    /**
     * Roles this role also holds, each by its full name: a role of this contract,
     * a default role of a consumed provider, or `member` or `viewer`.
     *
     * @generated from field: repeated string includes = 4;
     */
    includes: string[];
    /**
     * Capabilities this contract consumes that the role holds, from providers
     * that declare no default role.
     *
     * @generated from field: repeated string consumed_groups = 5;
     */
    consumedGroups: string[];
    /**
     * The platform roles that include this role beside `admin`: MEMBERS adds
     * `member`, EVERYONE adds `member` and `viewer`. Unset or UNSPECIFIED means
     * `admin` alone. No other value is admitted. See file header.
     *
     * @generated from field: bones.v1.CapabilityAudience audience = 6;
     */
    audience: CapabilityAudience;
};
/**
 * Describes the message bones.v1.DefaultRole.
 * Use `create(DefaultRoleSchema)` to create a new message.
 */
export declare const DefaultRoleSchema: GenMessage<DefaultRole>;
/**
 * One permission of the declaring workload that a consumed capability's
 * provider enforces.
 *
 * @generated from message bones.v1.EnforcedPermission
 */
export type EnforcedPermission = Message<"bones.v1.EnforcedPermission"> & {
    /**
     * A scope in the declaring workload's own namespace,
     * `<namespace>:<resource>:<access>`.
     *
     * @generated from field: string scope = 1;
     */
    scope: string;
    /**
     * A capability this contract consumes, whose provider enforces `scope` on
     * its methods declaring `authz.consumer_permission`.
     *
     * @generated from field: string capability = 2;
     */
    capability: string;
};
/**
 * Describes the message bones.v1.EnforcedPermission.
 * Use `create(EnforcedPermissionSchema)` to create a new message.
 */
export declare const EnforcedPermissionSchema: GenMessage<EnforcedPermission>;
/**
 * One declared argument of an error code: the name a catalog placeholder
 * refers to and the kind of value the emitter always supplies for it.
 *
 * @generated from message bones.v1.ErrorArgDeclaration
 */
export type ErrorArgDeclaration = Message<"bones.v1.ErrorArgDeclaration"> & {
    /**
     * The placeholder name, e.g. `seat` for `{seat}` in the catalog string.
     *
     * @generated from field: string name = 1;
     */
    name: string;
    /**
     * The kind of value carried in `bones.v1.ErrorArg`.
     *
     * @generated from field: bones.v1.ErrorArgKind kind = 2;
     */
    kind: ErrorArgKind;
};
/**
 * Describes the message bones.v1.ErrorArgDeclaration.
 * Use `create(ErrorArgDeclarationSchema)` to create a new message.
 */
export declare const ErrorArgDeclarationSchema: GenMessage<ErrorArgDeclaration>;
/**
 * One capability a service depends on, and the authority it intends to
 * exercise against it.
 *
 * This is a request, not a grant. See the file header.
 *
 * @generated from message bones.v1.RequiredCapability
 */
export type RequiredCapability = Message<"bones.v1.RequiredCapability"> & {
    /**
     * Allocated capability name, in the platform's capability vocabulary.
     * An entry naming nothing declares no dependency and is refused rather
     * than skipped: a dependency the service cannot name is one nothing can
     * bind, and dropping it would let the service serve without it.
     *
     * @generated from field: string name = 1;
     */
    name: string;
    /**
     * Scopes the service intends to exercise against `name`. Empty means it
     * reaches the provider without exercising any named authority — true of a
     * dependency consumed only as transport or attestation.
     *
     * @generated from field: repeated string scopes = 2;
     */
    scopes: string[];
};
/**
 * Describes the message bones.v1.RequiredCapability.
 * Use `create(RequiredCapabilitySchema)` to create a new message.
 */
export declare const RequiredCapabilitySchema: GenMessage<RequiredCapability>;
/**
 * Text a person reads in place of an identifier.
 *
 * @generated from message bones.v1.Label
 */
export type Label = Message<"bones.v1.Label"> & {
    /**
     * The label in the platform's source language, English. Mandatory and
     * non-empty; plain text, one short phrase, never the identifier it labels.
     *
     * @generated from field: string text = 1;
     */
    text: string;
    /**
     * Translations of `text`, keyed by BCP 47 language tag ("fr", "es", "he").
     * A viewer whose language has no entry reads `text`.
     *
     * @generated from field: map<string, string> translations = 2;
     */
    translations: {
        [key: string]: string;
    };
};
/**
 * Describes the message bones.v1.Label.
 * Use `create(LabelSchema)` to create a new message.
 */
export declare const LabelSchema: GenMessage<Label>;
/**
 * The label of one capability this contract provides.
 *
 * @generated from message bones.v1.CapabilityLabel
 */
export type CapabilityLabel = Message<"bones.v1.CapabilityLabel"> & {
    /**
     * A capability this contract provides, exactly as `capability` or
     * `provided_capabilities` names it.
     *
     * @generated from field: string name = 1;
     */
    name: string;
    /**
     * @generated from field: bones.v1.Label label = 2;
     */
    label?: Label | undefined;
};
/**
 * Describes the message bones.v1.CapabilityLabel.
 * Use `create(CapabilityLabelSchema)` to create a new message.
 */
export declare const CapabilityLabelSchema: GenMessage<CapabilityLabel>;
/**
 * The label of one scope this contract's RPCs require or it declares in
 * `provided_broker_scopes`.
 *
 * @generated from message bones.v1.PermissionLabel
 */
export type PermissionLabel = Message<"bones.v1.PermissionLabel"> & {
    /**
     * A scope named in some `authz.requires` or `provided_broker_scopes` entry
     * of this contract, byte-identical.
     *
     * @generated from field: string scope = 1;
     */
    scope: string;
    /**
     * @generated from field: bones.v1.Label label = 2;
     */
    label?: Label | undefined;
    /**
     * Marks the scope as a disclosure permission: holding it releases personal
     * data to agents, so an organization grants it only once an administrator
     * has turned it on. Absent means the scope is not a disclosure permission.
     *
     * @generated from field: bones.v1.AgentDisclosureLabel agent_disclosure = 3;
     */
    agentDisclosure?: AgentDisclosureLabel | undefined;
};
/**
 * Describes the message bones.v1.PermissionLabel.
 * Use `create(PermissionLabelSchema)` to create a new message.
 */
export declare const PermissionLabelSchema: GenMessage<PermissionLabel>;
/**
 * What an administrator reads before letting agents hold a disclosure
 * permission.
 *
 * @generated from message bones.v1.AgentDisclosureLabel
 */
export type AgentDisclosureLabel = Message<"bones.v1.AgentDisclosureLabel"> & {
    /**
     * The data the permission releases.
     *
     * @generated from field: bones.v1.Label text = 1;
     */
    text?: Label | undefined;
    /**
     * Where that data goes once it is released.
     *
     * @generated from field: bones.v1.Label data_destination_note = 2;
     */
    dataDestinationNote?: Label | undefined;
};
/**
 * Describes the message bones.v1.AgentDisclosureLabel.
 * Use `create(AgentDisclosureLabelSchema)` to create a new message.
 */
export declare const AgentDisclosureLabelSchema: GenMessage<AgentDisclosureLabel>;
/**
 * What one field is to an agent acting under a person's delegation. An unset
 * oneof, `requires: ""` and `open: false` declare nothing. See file header.
 *
 * @generated from message bones.v1.AgentDisclosure
 */
export type AgentDisclosure = Message<"bones.v1.AgentDisclosure"> & {
    /**
     * @generated from oneof bones.v1.AgentDisclosure.disclosure
     */
    disclosure: {
        /**
         * The scope the delegation's operations must include.
         *
         * @generated from field: string requires = 1;
         */
        value: string;
        case: "requires";
    } | {
        /**
         * The field is returned to agents as normal.
         *
         * @generated from field: bool open = 2;
         */
        value: boolean;
        case: "open";
    } | {
        case: undefined;
        value?: undefined;
    };
};
/**
 * Describes the message bones.v1.AgentDisclosure.
 * Use `create(AgentDisclosureSchema)` to create a new message.
 */
export declare const AgentDisclosureSchema: GenMessage<AgentDisclosure>;
/**
 * One scope of a provided capability that no RPC requires and a broker
 * enforces.
 *
 * @generated from message bones.v1.BrokerScope
 */
export type BrokerScope = Message<"bones.v1.BrokerScope"> & {
    /**
     * A capability this contract provides, exactly as `capability` or
     * `provided_capabilities` names it.
     *
     * @generated from field: string capability = 1;
     */
    capability: string;
    /**
     * The CanonicalClaim scope, carrying no subject: `<ns>:events:subscribe`
     * for the provider's own events, `<ns>:events:<topic>:subscribe` for one
     * live-only topic of them, `<ns>:events:<topic>:subscribe:own` for one
     * topic of the holder's own entity's events only, or `<ns>:<right>` for a
     * broker's own right.
     * The file header holds its forms and the complete refusal list.
     *
     * @generated from field: string scope = 2;
     */
    scope: string;
    /**
     * A capability that implies this scope. Applies only to the own-events
     * form `<ns>:events:<topic>:subscribe:own`, and names a capability the same
     * provider provides. When set, every workload that holds the named
     * capability, through its own standing grant or its consumption, is granted
     * this broker scope without a grant record.
     * Only while the holder holds that capability; the scope drops at the next
     * mint once it is withdrawn.
     * Empty: nothing is implied; the scope is granted only by consuming
     * `capability` or by an explicit grant. Names a capability by the same
     * grammar as `capability`.
     *
     * @generated from field: string implied_by = 3;
     */
    impliedBy: string;
};
/**
 * Describes the message bones.v1.BrokerScope.
 * Use `create(BrokerScopeSchema)` to create a new message.
 */
export declare const BrokerScopeSchema: GenMessage<BrokerScope>;
/**
 * One permission group: a provided capability and the scopes it confers.
 *
 * @generated from message bones.v1.CapabilityScopes
 */
export type CapabilityScopes = Message<"bones.v1.CapabilityScopes"> & {
    /**
     * A capability this contract provides, exactly as `capability` or
     * `provided_capabilities` names it.
     *
     * @generated from field: string capability = 1;
     */
    capability: string;
    /**
     * The scopes holding the capability confers, byte-identical to how
     * `authz.requires` or `provided_broker_scopes` names them.
     *
     * @generated from field: repeated string scopes = 2;
     */
    scopes: string[];
};
/**
 * Describes the message bones.v1.CapabilityScopes.
 * Use `create(CapabilityScopesSchema)` to create a new message.
 */
export declare const CapabilityScopesSchema: GenMessage<CapabilityScopes>;
/**
 * One provided capability flagged as conferring approval of a class of
 * action.
 *
 * @generated from message bones.v1.ApprovalCapability
 */
export type ApprovalCapability = Message<"bones.v1.ApprovalCapability"> & {
    /**
     * A capability this contract provides, exactly as `capability` or
     * `provided_capabilities` names it. It is also the name of the action class
     * its holders approve.
     *
     * @generated from field: string capability = 1;
     */
    capability: string;
    /**
     * What the class is called to a person who picks approvers: "Approve
     * refunds", never the identifier. `label.text` is mandatory and non-empty.
     *
     * @generated from field: bones.v1.Label label = 2;
     */
    label?: Label | undefined;
};
/**
 * Describes the message bones.v1.ApprovalCapability.
 * Use `create(ApprovalCapabilitySchema)` to create a new message.
 */
export declare const ApprovalCapabilitySchema: GenMessage<ApprovalCapability>;
/**
 * Authorization declaration attached to an RPC.
 *
 * @generated from message bones.v1.AuthzRule
 */
export type AuthzRule = Message<"bones.v1.AuthzRule"> & {
    /**
     * Whether a credential is required. See `AuthzKind`.
     *
     * @generated from field: bones.v1.AuthzKind kind = 1;
     */
    kind: AuthzKind;
    /**
     * Why the RPC is unauthenticated. Mandatory and non-empty for
     * AUTHZ_KIND_PUBLIC; ignored otherwise.
     *
     * @generated from field: string reason = 2;
     */
    reason: string;
    /**
     * CanonicalClaim scopes the caller must hold. Every listed scope
     * must be present — the list is a conjunction, so adding one can
     * only ever narrow who may call.
     *
     * Mandatory and non-empty for AUTHZ_KIND_AUTHENTICATED: an
     * authenticated RPC that names no scope would admit every
     * authenticated caller on the platform, which is the failure this
     * option exists to prevent. Must be empty for AUTHZ_KIND_PUBLIC,
     * which has no credential to read scopes from.
     *
     * @generated from field: repeated string requires = 3;
     */
    requires: string[];
    /**
     * Access a consumer permission must grant for this call: `read`, `act`, ...
     * (`[a-z][a-z0-9-]{0,31}`). Legal only with a non-empty `requires` and
     * exactly one `permission_key` field on the request. Empty: none. It is
     * checked in addition to every `requires` scope and only narrows. A call
     * whose key resolves to no permission, or whose caller lacks it, is denied.
     * A direct person call can hold it, and so can a person relayed by the
     * service that owns the key when `owner_relayed_person` is set. Acting,
     * delegated and every other relayed call is refused.
     *
     * @generated from field: string consumer_permission = 4;
     */
    consumerPermission: string;
    /**
     * Scopes a handler reads to widen what it does; the gate never requires
     * them.
     *
     * @generated from field: repeated string admits = 5;
     */
    admits: string[];
    /**
     * Also admit a person relayed, in one hop, by the service that owns the
     * permission key: the relaying workload is the direct peer and the key's
     * owner, the call stays in the person's organization, and the person (not
     * the relaying service) holds `consumer_permission` and every `requires`
     * scope. Legal only with a non-empty `requires` and a non-empty
     * `consumer_permission`; a service declaring it without relay admission
     * fails at startup. False: only a direct person call is admitted.
     *
     * @generated from field: bool owner_relayed_person = 6;
     */
    ownerRelayedPerson: boolean;
};
/**
 * Describes the message bones.v1.AuthzRule.
 * Use `create(AuthzRuleSchema)` to create a new message.
 */
export declare const AuthzRuleSchema: GenMessage<AuthzRule>;
/**
 * One resource attribute a credential can be narrowed on at a service.
 *
 * @generated from message bones.v1.AttributeDimension
 */
export type AttributeDimension = Message<"bones.v1.AttributeDimension"> & {
    /**
     * lower_snake_case, unique within the service.
     *
     * @generated from field: string name = 1;
     */
    name: string;
    /**
     * @generated from field: bones.v1.AttributeType type = 2;
     */
    type: AttributeType;
    /**
     * UNSPECIFIED is invalid.
     *
     * @generated from field: bones.v1.AttributePolarity polarity = 3;
     */
    polarity: AttributePolarity;
    /**
     * UNSPECIFIED and EXACT both mean exact.
     *
     * @generated from field: bones.v1.AttributeMatching matching = 4;
     */
    matching: AttributeMatching;
    /**
     * Required if and only if `matching` is SEGMENT_PREFIX, forbidden
     * otherwise. Exactly one character, not whitespace, `*`, `?` or `>`.
     *
     * @generated from field: string separator = 5;
     */
    separator: string;
    /**
     * Human label of the dimension, per locale. Consumers render it and
     * never fall back to `name`.
     *
     * @generated from field: bones.v1.Label label = 6;
     */
    label?: Label | undefined;
};
/**
 * Describes the message bones.v1.AttributeDimension.
 * Use `create(AttributeDimensionSchema)` to create a new message.
 */
export declare const AttributeDimensionSchema: GenMessage<AttributeDimension>;
/**
 * The MCP projection of one RPC. The shape of the call is
 * `bones.v1.call_shape`, not a field here.
 *
 * @generated from message bones.v1.McpProjection
 */
export type McpProjection = Message<"bones.v1.McpProjection"> & {
    /**
     * Optional human title. Name and description come from the RPC and its
     * comments.
     *
     * @generated from field: string title = 2;
     */
    title: string;
    /**
     * This write only adds state: it never changes or removes what already
     * exists. Absent or false means the write may be destructive. Illegal on a
     * NO_SIDE_EFFECTS RPC.
     *
     * @generated from field: bool additive = 3;
     */
    additive: boolean;
};
/**
 * Describes the message bones.v1.McpProjection.
 * Use `create(McpProjectionSchema)` to create a new message.
 */
export declare const McpProjectionSchema: GenMessage<McpProjection>;
/**
 * A message declared as a managed resource.
 *
 * @generated from message bones.v1.ResourceOption
 */
export type ResourceOption = Message<"bones.v1.ResourceOption"> & {
    /**
     * The Terraform noun, lower_snake_case.
     *
     * @generated from field: string type = 1;
     */
    type: string;
    /**
     * The field of the message that identifies an instance.
     *
     * @generated from field: string identity_field = 2;
     */
    identityField: string;
    /**
     * Per-verb RPC overrides.
     *
     * @generated from field: bones.v1.ResourceMethods methods = 3;
     */
    methods?: ResourceMethods | undefined;
};
/**
 * Describes the message bones.v1.ResourceOption.
 * Use `create(ResourceOptionSchema)` to create a new message.
 */
export declare const ResourceOptionSchema: GenMessage<ResourceOption>;
/**
 * The RPCs implementing each verb of a resource. Each is the name of a method
 * in the same service; empty means the AIP convention `<Verb><Message>`, and
 * `List<Message>s` for list.
 *
 * @generated from message bones.v1.ResourceMethods
 */
export type ResourceMethods = Message<"bones.v1.ResourceMethods"> & {
    /**
     * @generated from field: string create = 1;
     */
    create: string;
    /**
     * @generated from field: string get = 2;
     */
    get: string;
    /**
     * @generated from field: string update = 3;
     */
    update: string;
    /**
     * @generated from field: string delete = 4;
     */
    delete: string;
    /**
     * @generated from field: string list = 5;
     */
    list: string;
};
/**
 * Describes the message bones.v1.ResourceMethods.
 * Use `create(ResourceMethodsSchema)` to create a new message.
 */
export declare const ResourceMethodsSchema: GenMessage<ResourceMethods>;
/**
 * A domain event declared as a trigger.
 *
 * @generated from message bones.v1.AutomationTrigger
 */
export type AutomationTrigger = Message<"bones.v1.AutomationTrigger"> & {
    /**
     * What a person picking a trigger reads, in domain terms. Mandatory.
     *
     * @generated from field: bones.v1.Label label = 1;
     */
    label?: Label | undefined;
};
/**
 * Describes the message bones.v1.AutomationTrigger.
 * Use `create(AutomationTriggerSchema)` to create a new message.
 */
export declare const AutomationTriggerSchema: GenMessage<AutomationTrigger>;
/**
 * A public RPC declared as an action.
 *
 * @generated from message bones.v1.AutomationAction
 */
export type AutomationAction = Message<"bones.v1.AutomationAction"> & {
    /**
     * What a person picking a step reads, in domain terms. Mandatory.
     *
     * @generated from field: bones.v1.Label label = 1;
     */
    label?: Label | undefined;
    /**
     * What running the action changes. UNSPECIFIED is refused.
     *
     * @generated from field: bones.v1.ActionEffect effect = 2;
     */
    effect: ActionEffect;
    /**
     * How a repeat of one business operation behaves. Mandatory unless the
     * effect is PURE, which is natural by definition.
     *
     * @generated from field: bones.v1.IdempotencyMode idempotency = 3;
     */
    idempotency: IdempotencyMode;
    /**
     * Top-level request fields that identify one business operation. Required
     * and non-empty if and only if `idempotency` is KEYED.
     *
     * @generated from field: repeated string idempotency_key_fields = 4;
     */
    idempotencyKeyFields: string[];
    /**
     * Only a person's own signed press runs this action; no automation step
     * may call it.
     *
     * @generated from field: bool person_reserved = 5;
     */
    personReserved: boolean;
    /**
     * The action changes state the product's planner owns, and the product
     * pins an automation's change so its planner respects it.
     *
     * @generated from field: bool planner_pinned = 6;
     */
    plannerPinned: boolean;
    /**
     * Set on a read action that finds instances of one kind of entity, so a
     * form renders a parameter of that kind as a picker over this action.
     *
     * @generated from field: bones.v1.EntityResolver resolves = 7;
     */
    resolves?: EntityResolver | undefined;
};
/**
 * Describes the message bones.v1.AutomationAction.
 * Use `create(AutomationActionSchema)` to create a new message.
 */
export declare const AutomationActionSchema: GenMessage<AutomationAction>;
/**
 * How a read action turns a person's search text into candidates. Every path
 * is a dot-separated list of proto field names.
 *
 * Paging is read from the RPC, never declared here: a resolver is paged when
 * its request has a top-level `bones.v1.PageRequest` field and its response a
 * top-level `bones.v1.PageResponse` field. Any other resolver answers all its
 * candidates at once.
 *
 * @generated from message bones.v1.EntityResolver
 */
export type EntityResolver = Message<"bones.v1.EntityResolver"> & {
    /**
     * The top-level string field of the request that takes the search text.
     *
     * @generated from field: string query_field = 1;
     */
    queryField: string;
    /**
     * The repeated message field of the response that holds the candidates.
     *
     * @generated from field: string results_field = 2;
     */
    resultsField: string;
    /**
     * The field of a candidate whose value a binding receives.
     *
     * @generated from field: string value_field = 3;
     */
    valueField: string;
    /**
     * The field of a candidate a person reads.
     *
     * @generated from field: string label_field = 4;
     */
    labelField: string;
    /**
     * The bare name of the `bones.v1.batch_of` RPC of the same service that
     * finds candidates again from the values bindings already hold, so a form
     * shows the label of a saved value. It batches a get whose key is what
     * `value_field` holds: the values are its request's keys, every other
     * request field stays unset, and the `item` of each result is a candidate,
     * read through `value_field` and `label_field`. It is a NO_SIDE_EFFECTS read
     * under this action's own authorization, so whoever may search may look up.
     * A value answered with an error has no label to show. Empty means the
     * action only searches.
     *
     * @generated from field: string lookup_method = 5;
     */
    lookupMethod: string;
};
/**
 * Describes the message bones.v1.EntityResolver.
 * Use `create(EntityResolverSchema)` to create a new message.
 */
export declare const EntityResolverSchema: GenMessage<EntityResolver>;
/**
 * What a string field's value refers to.
 *
 * @generated from message bones.v1.FieldReference
 */
export type FieldReference = Message<"bones.v1.FieldReference"> & {
    /**
     * @generated from oneof bones.v1.FieldReference.target
     */
    target: {
        /**
         * The referenced field, `<package>.<Message>.<field>`, on a
         * `bones.v1.resource` message; the same format as `defaulted_from`.
         *
         * @generated from field: string field = 1;
         */
        value: string;
        case: "field";
    } | {
        /**
         * Declares the value names a principal id that must belong to the
         * caller's organization; a hint only, grants nothing. The server
         * verifies membership and authorizes the write; no consumer auto-fills
         * or trusts it.
         *
         * @generated from field: bool principal = 2;
         */
        value: boolean;
        case: "principal";
    } | {
        case: undefined;
        value?: undefined;
    };
};
/**
 * Describes the message bones.v1.FieldReference.
 * Use `create(FieldReferenceSchema)` to create a new message.
 */
export declare const FieldReferenceSchema: GenMessage<FieldReference>;
/**
 * The kind of an error argument, matching the member of `bones.v1.ErrorArg`
 * that carries it. The members are prefixed because proto enum values share
 * their enum's scope.
 *
 * @generated from enum bones.v1.ErrorArgKind
 */
export declare enum ErrorArgKind {
    /**
     * No declared kind. A declaration with it is refused.
     *
     * @generated from enum value: ERROR_ARG_KIND_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * `ErrorArg.string`: text, for `{x}` and `{x, select, ...}`.
     *
     * @generated from enum value: ERROR_ARG_KIND_STRING = 1;
     */
    STRING = 1,
    /**
     * `ErrorArg.int64`: a whole number, for `{x, number}` and `{x, plural, ...}`.
     *
     * @generated from enum value: ERROR_ARG_KIND_INT64 = 2;
     */
    INT64 = 2,
    /**
     * `ErrorArg.double`: a real number, for `{x, number}` and `{x, plural, ...}`.
     *
     * @generated from enum value: ERROR_ARG_KIND_DOUBLE = 3;
     */
    DOUBLE = 3,
    /**
     * `ErrorArg.timestamp`: an instant, for `{x, date, ...}` and `{x, time, ...}`.
     *
     * @generated from enum value: ERROR_ARG_KIND_TIMESTAMP = 4;
     */
    TIMESTAMP = 4
}
/**
 * Describes the enum bones.v1.ErrorArgKind.
 */
export declare const ErrorArgKindSchema: GenEnum<ErrorArgKind>;
/**
 * Who a product's capability is granted to when an organization enables the
 * product. For values 1 to 3 each value includes every role of the values
 * before it. Values 4 to 8 are not ordinal: they sit outside that ordering,
 * and readers never compare audience values numerically.
 *
 * @generated from enum bones.v1.CapabilityAudience
 */
export declare enum CapabilityAudience {
    /**
     * No declaration. The capability is never part of a default grant.
     *
     * @generated from enum value: CAPABILITY_AUDIENCE_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * Granted to the `admin` role.
     *
     * @generated from enum value: CAPABILITY_AUDIENCE_ADMINISTRATORS = 1;
     */
    ADMINISTRATORS = 1,
    /**
     * Granted to the `admin` and `member` roles.
     *
     * @generated from enum value: CAPABILITY_AUDIENCE_MEMBERS = 2;
     */
    MEMBERS = 2,
    /**
     * Granted to the `admin`, `member` and `viewer` roles.
     *
     * @generated from enum value: CAPABILITY_AUDIENCE_EVERYONE = 3;
     */
    EVERYONE = 3,
    /**
     * Granted to admin and member, but only through a product that consumes it,
     * bound to that product's workload-facing server; never by the provider's own
     * enablement nor by hand.
     *
     * @generated from enum value: CAPABILITY_AUDIENCE_MEMBERS_RELAYED = 4;
     */
    MEMBERS_RELAYED = 4,
    /**
     * An operator capability: never part of a default grant, granted only to a
     * role in the platform organization, bound only to a person, never
     * delegable, and appointed by two platform administrators.
     *
     * @generated from enum value: CAPABILITY_AUDIENCE_PLATFORM_OPERATORS = 5;
     */
    PLATFORM_OPERATORS = 5,
    /**
     * Granted to the `purchaser` role alone, which `admin` includes; needs no
     * product enablement. Only a platform-organization provider declares it, and
     * never on an approval, platform-operator or service-only `svc:` group.
     *
     * @generated from enum value: CAPABILITY_AUDIENCE_PURCHASERS = 6;
     */
    PURCHASERS = 6,
    /**
     * Held through membership of the organization, whatever the person's role,
     * with no role grant and no product enablement. Only a platform-organization
     * provider declares it, on a group whose every method is a read, and never on
     * an approval, platform-operator or `svc:` group.
     *
     * @generated from enum value: CAPABILITY_AUDIENCE_ORGANIZATION_PEOPLE = 7;
     */
    ORGANIZATION_PEOPLE = 7,
    /**
     * Granted to the `admin` role of every organization, with no product
     * enablement. Only a platform-organization provider declares it, on the
     * capability to accept platform agreements alone, and never on an approval,
     * platform-operator or service-only `svc:` group.
     *
     * @generated from enum value: CAPABILITY_AUDIENCE_ORGANIZATION_ADMINISTRATORS = 8;
     */
    ORGANIZATION_ADMINISTRATORS = 8
}
/**
 * Describes the enum bones.v1.CapabilityAudience.
 */
export declare const CapabilityAudienceSchema: GenEnum<CapabilityAudience>;
/**
 * Whether an RPC requires a credential at all.
 *
 * This is the only authorization question answerable before a
 * credential is parsed, which is why it is a declaration rather than a
 * scope. Everything else an RPC requires is expressed in
 * `AuthzRule.requires`.
 *
 * @generated from enum bones.v1.AuthzKind
 */
export declare enum AuthzKind {
    /**
     * No declaration. Enforcement denies the RPC — the option must name
     * a kind explicitly for the RPC to be reachable.
     *
     * @generated from enum value: AUTHZ_KIND_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * Served without authentication. `reason` is mandatory and must be
     * non-empty: an unauthenticated route is a decision that has to be
     * justified in the contract where reviewers can see it.
     *
     * Kept at its original pre-migration number (3) deliberately: a
     * stale vendored copy that still declares the old principal-class
     * enum will resolve this value identically under both schemas,
     * keeping genuinely-public declarations working across a
     * stale/new vendor mismatch instead of breaking them.
     *
     * @generated from enum value: AUTHZ_KIND_PUBLIC = 3;
     */
    PUBLIC = 3,
    /**
     * Requires a verified credential, plus every scope named in
     * `AuthzRule.requires`. The principal's class is irrelevant: a
     * workload, a human, and a delegated on-behalf-of token are all
     * admitted on identical terms if they hold the required scopes.
     *
     * @generated from enum value: AUTHZ_KIND_AUTHENTICATED = 4;
     */
    AUTHENTICATED = 4
}
/**
 * Describes the enum bones.v1.AuthzKind.
 */
export declare const AuthzKindSchema: GenEnum<AuthzKind>;
/**
 * The type of values a dimension carries.
 *
 * @generated from enum bones.v1.AttributeType
 */
export declare enum AttributeType {
    /**
     * No declaration. Invalid on a declared dimension.
     *
     * @generated from enum value: ATTRIBUTE_TYPE_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * @generated from enum value: ATTRIBUTE_TYPE_STRING = 1;
     */
    STRING = 1,
    /**
     * @generated from enum value: ATTRIBUTE_TYPE_UUID = 2;
     */
    UUID = 2
}
/**
 * Describes the enum bones.v1.AttributeType.
 */
export declare const AttributeTypeSchema: GenEnum<AttributeType>;
/**
 * What an absent restriction on a dimension means.
 *
 * @generated from enum bones.v1.AttributePolarity
 */
export declare enum AttributePolarity {
    /**
     * No declaration. Invalid.
     *
     * @generated from enum value: ATTRIBUTE_POLARITY_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * Nothing is permitted until the authority names a value; absent denies.
     *
     * @generated from enum value: ATTRIBUTE_POLARITY_GRANTED = 1;
     */
    GRANTED = 1,
    /**
     * Everything the scopes reach is permitted until a restriction names
     * values; absent permits.
     *
     * @generated from enum value: ATTRIBUTE_POLARITY_NARROWABLE = 2;
     */
    NARROWABLE = 2
}
/**
 * Describes the enum bones.v1.AttributePolarity.
 */
export declare const AttributePolaritySchema: GenEnum<AttributePolarity>;
/**
 * How a restriction value is compared with a request value.
 *
 * @generated from enum bones.v1.AttributeMatching
 */
export declare enum AttributeMatching {
    /**
     * Same as EXACT.
     *
     * @generated from enum value: ATTRIBUTE_MATCHING_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * @generated from enum value: ATTRIBUTE_MATCHING_EXACT = 1;
     */
    EXACT = 1,
    /**
     * A value is a list of segments split on `separator`; a prefix covers every
     * value beneath it.
     *
     * @generated from enum value: ATTRIBUTE_MATCHING_SEGMENT_PREFIX = 2;
     */
    SEGMENT_PREFIX = 2
}
/**
 * Describes the enum bones.v1.AttributeMatching.
 */
export declare const AttributeMatchingSchema: GenEnum<AttributeMatching>;
/**
 * What kind of call an RPC is.
 *
 * @generated from enum bones.v1.CallShape
 */
export declare enum CallShape {
    /**
     * No declaration. Derived from the signature: unary and client stream. A
     * server stream is refused until it declares one of the values below.
     *
     * @generated from enum value: CALL_SHAPE_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * One request, one response.
     *
     * @generated from enum value: CALL_SHAPE_UNARY = 1;
     */
    UNARY = 1,
    /**
     * A stream of requests, one response.
     *
     * @generated from enum value: CALL_SHAPE_CLIENT_STREAM = 2;
     */
    CLIENT_STREAM = 2,
    /**
     * A server stream that ends.
     *
     * @generated from enum value: CALL_SHAPE_FINITE_STREAM = 3;
     */
    FINITE_STREAM = 3,
    /**
     * A server stream with no end: a subscription.
     *
     * @generated from enum value: CALL_SHAPE_UNBOUNDED_STREAM = 4;
     */
    UNBOUNDED_STREAM = 4,
    /**
     * A long-running operation: an operation handle that completes later.
     *
     * @generated from enum value: CALL_SHAPE_LONG_RUNNING = 5;
     */
    LONG_RUNNING = 5
}
/**
 * Describes the enum bones.v1.CallShape.
 */
export declare const CallShapeSchema: GenEnum<CallShape>;
/**
 * What running an action changes in the world.
 *
 * @generated from enum bones.v1.ActionEffect
 */
export declare enum ActionEffect {
    /**
     * No declaration. Refused.
     *
     * @generated from enum value: ACTION_EFFECT_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * No effect outside the action's own result: a read action.
     *
     * @generated from enum value: ACTION_EFFECT_PURE = 1;
     */
    PURE = 1,
    /**
     * An effect confined to a scope that is discarded, never compensated.
     *
     * @generated from enum value: ACTION_EFFECT_EPHEMERAL = 2;
     */
    EPHEMERAL = 2,
    /**
     * A lasting effect the product can undo.
     *
     * @generated from enum value: ACTION_EFFECT_COMPENSABLE = 3;
     */
    COMPENSABLE = 3,
    /**
     * A lasting effect nothing undoes: an irreversible action.
     *
     * @generated from enum value: ACTION_EFFECT_POINT_OF_NO_RETURN = 4;
     */
    POINT_OF_NO_RETURN = 4
}
/**
 * Describes the enum bones.v1.ActionEffect.
 */
export declare const ActionEffectSchema: GenEnum<ActionEffect>;
/**
 * How a repeated invocation of one business operation behaves.
 *
 * @generated from enum bones.v1.IdempotencyMode
 */
export declare enum IdempotencyMode {
    /**
     * No declaration. Refused unless the effect is PURE.
     *
     * @generated from enum value: IDEMPOTENCY_MODE_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * Repeating the action is harmless by nature.
     *
     * @generated from enum value: IDEMPOTENCY_MODE_NATURAL = 1;
     */
    NATURAL = 1,
    /**
     * Repeating with the same values of `idempotency_key_fields` is
     * deduplicated by the product.
     *
     * @generated from enum value: IDEMPOTENCY_MODE_KEYED = 2;
     */
    KEYED = 2
}
/**
 * Describes the enum bones.v1.IdempotencyMode.
 */
export declare const IdempotencyModeSchema: GenEnum<IdempotencyMode>;
/**
 * How sensitive a field's data is. Each value is more sensitive than the
 * values before it.
 *
 * @generated from enum bones.v1.DataClassification
 */
export declare enum DataClassification {
    /**
     * Unclassified. Never a classification: a check refuses a covered field
     * in this state, and it reads the same as the option being absent.
     *
     * @generated from enum value: DATA_CLASSIFICATION_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * Anyone may see it.
     *
     * @generated from enum value: DATA_CLASSIFICATION_PUBLIC = 1;
     */
    PUBLIC = 1,
    /**
     * Any member of the organization may see it.
     *
     * @generated from enum value: DATA_CLASSIFICATION_INTERNAL = 2;
     */
    INTERNAL = 2,
    /**
     * Only those the organization authorizes may see it; personal data is at
     * least this.
     *
     * @generated from enum value: DATA_CLASSIFICATION_CONFIDENTIAL = 3;
     */
    CONFIDENTIAL = 3,
    /**
     * Credentials, payment and special-category data; never leaves the
     * product except to destinations cleared for it.
     *
     * @generated from enum value: DATA_CLASSIFICATION_RESTRICTED = 4;
     */
    RESTRICTED = 4
}
/**
 * Describes the enum bones.v1.DataClassification.
 */
export declare const DataClassificationSchema: GenEnum<DataClassification>;
/**
 * The format a string field's value takes.
 *
 * @generated from enum bones.v1.ValueFormat
 */
export declare enum ValueFormat {
    /**
     * No declared format.
     *
     * @generated from enum value: VALUE_FORMAT_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * A UUID.
     *
     * @generated from enum value: VALUE_FORMAT_UUID = 1;
     */
    UUID = 1,
    /**
     * An absolute URI per RFC 3986: it has a scheme. A syntax declaration
     * only; implies no scheme allowlist and no fetch. A consumer that
     * dereferences it applies its own scheme/host allowlist (SSRF).
     *
     * @generated from enum value: VALUE_FORMAT_URI = 2;
     */
    URI = 2
}
/**
 * Describes the enum bones.v1.ValueFormat.
 */
export declare const ValueFormatSchema: GenEnum<ValueFormat>;
/**
 * Singular predecessor of `provided_capabilities`, still read. Empty or
 * absent means this service is not enrolled as a capability provider.
 *
 * @generated from extension: string capability = 5102349;
 */
export declare const capability: GenExtension<ServiceOptions, string>;
/**
 * Capabilities this service must have bound before it can serve, with
 * the authority it intends to exercise against each. Absent means it
 * requires none. See file header for semantics.
 *
 * @generated from extension: repeated bones.v1.RequiredCapability required_capabilities = 5102350;
 */
export declare const required_capabilities: GenExtension<ServiceOptions, RequiredCapability[]>;
/**
 * Allocated capabilities this service serves. Naming one does not allocate
 * it. Absent means this service is not enrolled as a capability provider.
 * See file header for semantics.
 *
 * @generated from extension: repeated string provided_capabilities = 5102351;
 */
export declare const provided_capabilities: GenExtension<ServiceOptions, string[]>;
/**
 * Human labels for the capabilities this contract provides. See file header.
 *
 * @generated from extension: repeated bones.v1.CapabilityLabel capability_labels = 5102352;
 */
export declare const capability_labels: GenExtension<ServiceOptions, CapabilityLabel[]>;
/**
 * Human labels for every scope this contract's RPCs require or it declares
 * in `provided_broker_scopes`. See file header.
 *
 * @generated from extension: repeated bones.v1.PermissionLabel permission_labels = 5102353;
 */
export declare const permission_labels: GenExtension<ServiceOptions, PermissionLabel[]>;
/**
 * Scopes of a provided capability that a broker, not an RPC, enforces. See
 * file header.
 *
 * @generated from extension: repeated bones.v1.BrokerScope provided_broker_scopes = 5102354;
 */
export declare const provided_broker_scopes: GenExtension<ServiceOptions, BrokerScope[]>;
/**
 * Organization roles this service's capabilities are granted to when an
 * organization enables the product. Absent or UNSPECIFIED means never part
 * of a default grant. See file header.
 *
 * @generated from extension: bones.v1.CapabilityAudience capability_audience = 5102355;
 */
export declare const capability_audience: GenExtension<ServiceOptions, CapabilityAudience>;
/**
 * Task-level permission groups: each names a provided capability and the
 * scopes it confers. See file header.
 *
 * @generated from extension: repeated bones.v1.CapabilityScopes capability_scopes = 5102356;
 */
export declare const capability_scopes: GenExtension<ServiceOptions, CapabilityScopes[]>;
/**
 * Resource attribute dimensions a credential can be narrowed on at this
 * service. Absent means none. See file header.
 *
 * @generated from extension: repeated bones.v1.AttributeDimension attributes = 5102358;
 */
export declare const attributes: GenExtension<ServiceOptions, AttributeDimension[]>;
/**
 * Provided capabilities whose holders approve a class of action, each with
 * a human label. See file header.
 *
 * @generated from extension: repeated bones.v1.ApprovalCapability approval_capabilities = 5102376;
 */
export declare const approval_capabilities: GenExtension<ServiceOptions, ApprovalCapability[]>;
/**
 * Invitation reference namespaces this service serves. Naming one does not
 * allocate it: each name must sit inside a namespace allocated to the
 * declaring workload's org. The registry refuses tier-zero, reserved and bare
 * `platform` names, and any name that is also a capability. Only this provider
 * can read references in that namespace; anyone else gets NOT_FOUND. Absent
 * means the service serves none.
 *
 * @generated from extension: repeated string invitation_reference_namespaces = 5102381;
 */
export declare const invitation_reference_namespaces: GenExtension<ServiceOptions, string[]>;
/**
 * Permissions in this service's own namespace that a capability this
 * contract consumes enforces. See file header "Consumer permissions". An
 * entry grants the declaring workload no authority: the scope is granted
 * only to persons, by role grant.
 *
 * @generated from extension: repeated bones.v1.EnforcedPermission enforced_permissions = 5102384;
 */
export declare const enforced_permissions: GenExtension<ServiceOptions, EnforcedPermission[]>;
/**
 * Roles every organization that enables this product receives. See file
 * header.
 *
 * @generated from extension: repeated bones.v1.DefaultRole default_roles = 5102386;
 */
export declare const default_roles: GenExtension<ServiceOptions, DefaultRole[]>;
/**
 * Provided capabilities that confer their scopes only over a consuming
 * product's relay. See file header.
 *
 * @generated from extension: repeated string relay_only_capabilities = 5102392;
 */
export declare const relay_only_capabilities: GenExtension<ServiceOptions, string[]>;
/**
 * Declared error variants for this RPC. Variant names are
 * ALL_CAPS_SNAKE and must match a value in the service's
 * companion error enum. See file header for full semantics.
 *
 * @generated from extension: repeated string errors = 5102347;
 */
export declare const errors: GenExtension<MethodOptions, string[]>;
/**
 * Declared authorization requirement for this RPC. Absent option
 * means the RPC is denied to every caller. See file header.
 *
 * @generated from extension: bones.v1.AuthzRule authz = 5102348;
 */
export declare const authz: GenExtension<MethodOptions, AuthzRule>;
/**
 * Opts this RPC into the MCP projection. Absent means not projected. See
 * file header.
 *
 * @generated from extension: bones.v1.McpProjection mcp = 5102359;
 */
export declare const mcp: GenExtension<MethodOptions, McpProjection>;
/**
 * What kind of call this RPC is. Absent or UNSPECIFIED means derived from
 * the signature. Read by every projection. See file header.
 *
 * @generated from extension: bones.v1.CallShape call_shape = 5102362;
 */
export declare const call_shape: GenExtension<MethodOptions, CallShape>;
/**
 * The single-item method of the same service this RPC batches. Absent means
 * the RPC is not a batch form. See file header.
 *
 * @generated from extension: string batch_of = 5102367;
 */
export declare const batch_of: GenExtension<MethodOptions, string>;
/**
 * Declares this RPC an action of the product's automation surface. Absent
 * means organizations cannot automate it. See file header.
 *
 * @generated from extension: bones.v1.AutomationAction automation_action = 5102364;
 */
export declare const automation_action: GenExtension<MethodOptions, AutomationAction>;
/**
 * The unary List RPC of the same service whose request this server stream
 * accepts and whose items it streams. Absent means the RPC is not a list
 * stream. See file header.
 *
 * @generated from extension: string list_stream_of = 5102371;
 */
export declare const list_stream_of: GenExtension<MethodOptions, string>;
/**
 * The request carries the caller's top-level `string idempotency_key` and
 * the call is IDEMPOTENT under it, single or batch; the marking service
 * must record and replay the first answer per organization, workload, relayed
 * person and method.
 * Absent or false means the RPC takes no key. See file header.
 *
 * @generated from extension: bool idempotency_key = 5102375;
 */
export declare const idempotency_key: GenExtension<MethodOptions, boolean>;
/**
 * Marks an RPC whose authorization kind is AUTHZ_KIND_PUBLIC (no
 * credential) as eligible for public SDK documentation. AUTHZ_KIND_PUBLIC
 * never implies it. Absent or false means not eligible through this option.
 * See file header.
 *
 * @generated from extension: bool docs_public = 5102382;
 */
export declare const docs_public: GenExtension<MethodOptions, boolean>;
/**
 * Declares this message a managed resource. See file header.
 *
 * @generated from extension: bones.v1.ResourceOption resource = 5102361;
 */
export declare const resource: GenExtension<MessageOptions, ResourceOption>;
/**
 * Declares this domain-event message a trigger of the product's automation
 * surface. Absent means no automation starts from it. See file header.
 *
 * @generated from extension: bones.v1.AutomationTrigger automation_trigger = 5102363;
 */
export declare const automation_trigger: GenExtension<MessageOptions, AutomationTrigger>;
/**
 * The fully-qualified name of the message this message is instantiated
 * from. Absent means the message is not an instance of another message. See
 * file header.
 *
 * @generated from extension: string instance_of = 5102369;
 */
export declare const instance_of: GenExtension<MessageOptions, string>;
/**
 * The attribute dimension this field carries, naming one declared in the
 * service's `attributes`. See file header.
 *
 * @generated from extension: string attr = 5102360;
 */
export declare const attr: GenExtension<FieldOptions, string>;
/**
 * How sensitive this field's data is. Absent reads as
 * DATA_CLASSIFICATION_UNSPECIFIED, the unclassified state. See file header.
 *
 * @generated from extension: bones.v1.DataClassification classification = 5102365;
 */
export declare const classification: GenExtension<FieldOptions, DataClassification>;
/**
 * What this field denotes, as one term of the curated vocabulary (schema.org
 * core plus the extensions the platform curates), written with its
 * `schema:` prefix: `schema:startDate`. See file header.
 *
 * @generated from extension: string meaning = 5102368;
 */
export declare const meaning: GenExtension<FieldOptions, string>;
/**
 * The fully-qualified field (`<package>.<Message>.<field>`) on the
 * `instance_of` message that proposes this field's default. The value stays
 * overridable; absent means the field has no proposed default. See file
 * header.
 *
 * @generated from extension: string defaulted_from = 5102370;
 */
export declare const defaulted_from: GenExtension<FieldOptions, string>;
/**
 * F1: The sibling string field holding the definition id that types this
 * bones.v1.TypedValue. Every TypedValue field names its definition this way.
 *
 * @generated from extension: string typed_by = 5102372;
 */
export declare const typed_by: GenExtension<FieldOptions, string>;
/**
 * The single child write of the same service that each child in this
 * field passes through when it is written with its parent. Absent means
 * the field is not a nested write. See file header.
 *
 * @generated from extension: string nested_write_of = 5102373;
 */
export declare const nested_write_of: GenExtension<FieldOptions, string>;
/**
 * The format this string field's value takes. Absent reads as
 * VALUE_FORMAT_UNSPECIFIED, no declared format. On a repeated field it
 * applies to each element.
 *
 * @generated from extension: bones.v1.ValueFormat format = 5102377;
 */
export declare const format: GenExtension<FieldOptions, ValueFormat>;
/**
 * What this string field's value refers to. Absent means the field refers
 * to nothing declared. On a repeated field it applies to each element.
 *
 * @generated from extension: bones.v1.FieldReference references = 5102378;
 */
export declare const references: GenExtension<FieldOptions, FieldReference>;
/**
 * The request-guard factory a guard package exports for this case of a
 * requirement oneof. A requirement message annotates every case of the oneof
 * or none. A string case hands its value to the factory; a bool case selects
 * the factory when true.
 *
 * @generated from extension: string guard_factory = 5102383;
 */
export declare const guard_factory: GenExtension<FieldOptions, string>;
/**
 * This request field names the resource a consumer permission is resolved
 * for. A top-level singular or repeated `string`. Exactly one per request of
 * a method declaring `authz.consumer_permission`; illegal elsewhere.
 *
 * @generated from extension: bool permission_key = 5102385;
 */
export declare const permission_key: GenExtension<FieldOptions, boolean>;
/**
 * A `debug_redact` field also marked with this is left out of printed output
 * altogether, no key and no placeholder, in generated TypeScript only.
 * Generated Rust `Debug` prints the field as `[REDACTED]`. It has no effect on
 * a field without `debug_redact`.
 *
 * @generated from extension: bool omit_from_print = 5102387;
 */
export declare const omit_from_print: GenExtension<FieldOptions, boolean>;
/**
 * This string field is user-facing text to translate. On a repeated field it
 * applies to each element. Absent or false means the field is not marked.
 *
 * @generated from extension: bool translatable = 5102388;
 */
export declare const translatable: GenExtension<FieldOptions, boolean>;
/**
 * What an agent acting under a person's delegation may receive of this
 * field, and may send in it. Absent means nothing is declared. See file
 * header.
 *
 * @generated from extension: bones.v1.AgentDisclosure agent_disclosure = 5102390;
 */
export declare const agent_disclosure: GenExtension<FieldOptions, AgentDisclosure>;
/**
 * This enum value is output-only: the service reports it, but no request
 * may set it. A consumer that builds or validates a request, such as a
 * Terraform provider's schema or a conformance sampler, leaves it out of
 * the values a caller may choose; one that decodes a response still accepts
 * it. Absent reads as false: the value is settable.
 *
 * @generated from extension: bool output_only = 5102379;
 */
export declare const output_only: GenExtension<EnumValueOptions, boolean>;
/**
 * The typed arguments of this error code's message, in the order the code's
 * owner declares them. Goes on the value of the companion error enum that
 * `bones.v1.errors` names, so the code and its arguments are one
 * declaration. The code's catalog strings may use exactly these
 * placeholders, each with a compatible kind, and the `error-catalog` check
 * refuses a string that does not. Absent reads as no arguments. A name is
 * unique within the value and follows the `ErrorArg` key grammar
 * `^[a-z][a-z0-9_]{0,63}$`.
 *
 * @generated from extension: repeated bones.v1.ErrorArgDeclaration error_args = 5102380;
 */
export declare const error_args: GenExtension<EnumValueOptions, ErrorArgDeclaration[]>;
// ===== ./generated/bones/v1/errors_pb.d.ts =====
import type { GenFile, GenMessage } from "@bufbuild/protobuf/codegenv2";
import type { Timestamp } from "@bufbuild/protobuf/wkt";
import type { Message } from "@bufbuild/protobuf";
/**
 * Describes the file bones/v1/errors.proto.
 */
export declare const file_bones_v1_errors: GenFile;
/**
 * One typed argument of an error message. The viewer's client formats it in
 * the viewer's locale (ICU plural, select, number and date), so a service
 * carries the value and never an interpolated string.
 *
 * An argument is declared with its code in the emitter's proto. A field marked
 * `debug_redact` holds a secret and is never an argument.
 *
 * The member names are `string`, `int64`, `double` and `timestamp` so no
 * generated variant repeats the enum name; the JSON names stay `stringValue`,
 * `int64Value`, `doubleValue` and `timestampValue`.
 *
 * @generated from message bones.v1.ErrorArg
 */
export type ErrorArg = Message<"bones.v1.ErrorArg"> & {
    /**
     * @generated from oneof bones.v1.ErrorArg.value
     */
    value: {
        /**
         * @generated from field: string string = 1 [json_name = "stringValue"];
         */
        value: string;
        case: "string";
    } | {
        /**
         * @generated from field: int64 int64 = 2 [json_name = "int64Value"];
         */
        value: bigint;
        case: "int64";
    } | {
        /**
         * @generated from field: double double = 3 [json_name = "doubleValue"];
         */
        value: number;
        case: "double";
    } | {
        /**
         * @generated from field: google.protobuf.Timestamp timestamp = 4 [json_name = "timestampValue"];
         */
        value: Timestamp;
        case: "timestamp";
    } | {
        case: undefined;
        value?: undefined;
    };
};
/**
 * Describes the message bones.v1.ErrorArg.
 * Use `create(ErrorArgSchema)` to create a new message.
 */
export declare const ErrorArgSchema: GenMessage<ErrorArg>;
/**
 * A single field-level validation failure. Composed by services into a
 * Connect error envelope under `details` (one `ValidationFailure` per
 * failing field). Server-side request-validators typically emit one of
 * these per `validator`-style rule that fires on a request body.
 *
 * @generated from message bones.v1.ValidationFailure
 */
export type ValidationFailure = Message<"bones.v1.ValidationFailure"> & {
    /**
     * JSON Pointer to the offending field (RFC 6901), e.g. `/email`
     * or `/items/0/quantity`. Empty string for top-level failures.
     *
     * @generated from field: string field = 1;
     */
    field: string;
    /**
     * Human-readable description of what went wrong.
     *
     * @generated from field: string message = 2;
     */
    message: string;
    /**
     * Optional machine-readable rule identifier (e.g. `min_length`,
     * `format`, `range`). Empty when the failure doesn't map to a
     * discrete rule.
     *
     * @generated from field: string rule = 3;
     */
    rule: string;
    /**
     * Typed arguments of the message for `rule`, keyed by the placeholder name
     * in the `bones.validation.<rule>` catalog string. Never a `debug_redact`
     * field.
     *
     * @generated from field: map<string, bones.v1.ErrorArg> args = 4;
     */
    args: {
        [key: string]: ErrorArg;
    };
};
/**
 * Describes the message bones.v1.ValidationFailure.
 * Use `create(ValidationFailureSchema)` to create a new message.
 */
export declare const ValidationFailureSchema: GenMessage<ValidationFailure>;
/**
 * Why a call was refused, in the emitter's own vocabulary. Attached to the
 * Connect error envelope under `details`, once per error, so the caller can
 * read the emitted error code rather than only the coarse Connect code.
 *
 * SDK error types render the three values as a text token,
 * `[bones-error code=<code> emitter=<emitter>]`, so the
 * code survives any reporter that keeps only text.
 *
 * @generated from message bones.v1.ErrorInfo
 */
export type ErrorInfo = Message<"bones.v1.ErrorInfo"> & {
    /**
     * The emitted error code: the name of the value in the emitter's error
     * enum, e.g. `GRANT_MISSING`. Upper-case letters, digits and underscores,
     * starting with a letter, at most 128 characters.
     *
     * @generated from field: string code = 1;
     */
    code: string;
    /**
     * The deployable that emitted the error, e.g. `payments`. Lower-case
     * letters, digits, `.`, `_` and `-`, at most 128 characters. Stamped by the
     * transport layer of the emitting service; empty until then.
     *
     * @generated from field: string emitter = 2;
     */
    emitter: string;
    /**
     * Typed arguments of the message for `code`, keyed by the placeholder name
     * in the `<emitter>.errors.<CODE>` catalog string. Each is declared with
     * the code in the emitter's proto. Never a `debug_redact` field.
     *
     * @generated from field: map<string, bones.v1.ErrorArg> args = 4;
     */
    args: {
        [key: string]: ErrorArg;
    };
};
/**
 * Describes the message bones.v1.ErrorInfo.
 * Use `create(ErrorInfoSchema)` to create a new message.
 */
export declare const ErrorInfoSchema: GenMessage<ErrorInfo>;
// ===== ./generated/bones/v1/pagination_pb.d.ts =====
import type { GenEnum, GenFile, GenMessage } from "@bufbuild/protobuf/codegenv2";
import type { Message } from "@bufbuild/protobuf";
/**
 * Describes the file bones/v1/pagination.proto.
 */
export declare const file_bones_v1_pagination: GenFile;
/**
 * Cursor-based pagination request. Empty cursor = start; page_size 0 = server default.
 *
 *   message ListFoosRequest {
 *     bones.v1.PageRequest page = 1;
 *   }
 *
 * @generated from message bones.v1.PageRequest
 */
export type PageRequest = Message<"bones.v1.PageRequest"> & {
    /**
     * Opaque cursor returned by a previous PageResponse.next_cursor. Clients
     * must treat it as opaque. Empty string means start of collection.
     * The server SEALS each cursor using authenticated encryption, with an
     * expiry and bindings to service, method, organization, principal and query
     * hash. Before any query runs, the server authenticates and checks these
     * bindings and expiry. Public ErrorInfo reason strings are:
     * - CURSOR_INVALID: tampered cursor or wrong service, method, organization
     *   or principal scope.
     * - CURSOR_EXPIRED: authentic cursor whose expiry has passed.
     * - CURSOR_QUERY_MISMATCH: authentic, correctly scoped cursor whose query
     *   hash does not match the request.
     * Every rejection above happens before any query runs.
     *
     * @generated from field: string cursor = 1;
     */
    cursor: string;
    /**
     * Max items the server should return on this page.
     * 0 or unset means use the server default. Values above the server maximum
     * are clamped by the server, following AIP-158.
     *
     * @generated from field: uint32 page_size = 2;
     */
    pageSize: number;
};
/**
 * Describes the message bones.v1.PageRequest.
 * Use `create(PageRequestSchema)` to create a new message.
 */
export declare const PageRequestSchema: GenMessage<PageRequest>;
/**
 * Cursor-based pagination response. Empty next_cursor = no more pages.
 * `revision` doubles as the list-level ETag for cache validation.
 *
 *   message ListFoosResponse {
 *     repeated Foo items = 1;
 *     bones.v1.PageResponse page = 2;
 *   }
 *
 * @generated from message bones.v1.PageResponse
 */
export type PageResponse = Message<"bones.v1.PageResponse"> & {
    /**
     * Opaque cursor for the next page. Empty when no more pages.
     *
     * @generated from field: string next_cursor = 1;
     */
    nextCursor: string;
    /**
     * Collection-level revision/ETag — changes whenever anything visible under
     * the request's filter and caller authorization may have changed. Used for
     * list-level cache validation via if-none-match metadata.
     *
     * @generated from field: string revision = 2;
     */
    revision: string;
    /**
     * Size of the collection visible under the request's filter and caller
     * authorization, with the same scope as revision. Unset unless opted in.
     *
     * @generated from field: bones.v1.Total total = 3;
     */
    total?: Total | undefined;
};
/**
 * Describes the message bones.v1.PageResponse.
 * Use `create(PageResponseSchema)` to create a new message.
 */
export declare const PageResponseSchema: GenMessage<PageResponse>;
/**
 * A collection size and how it was obtained. Both KIND_ESTIMATE and KIND_EXACT count
 * only items visible under the request's filter and caller authorization,
 * with the same scope as PageResponse.revision. Table-wide or planner-only
 * estimates across organizations are forbidden.
 *
 * @generated from message bones.v1.Total
 */
export type Total = Message<"bones.v1.Total"> & {
    /**
     * @generated from field: uint64 value = 1;
     */
    value: bigint;
    /**
     * @generated from field: bones.v1.Total.Kind kind = 2;
     */
    kind: Total_Kind;
};
/**
 * Describes the message bones.v1.Total.
 * Use `create(TotalSchema)` to create a new message.
 */
export declare const TotalSchema: GenMessage<Total>;
/**
 * @generated from enum bones.v1.Total.Kind
 */
export declare enum Total_Kind {
    /**
     * @generated from enum value: KIND_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * An estimate within the request's filter and authorization; may be off.
     *
     * @generated from enum value: KIND_ESTIMATE = 1;
     */
    ESTIMATE = 1,
    /**
     * An exact count within the request's filter and authorization, computed
     * once per revision.
     *
     * @generated from enum value: KIND_EXACT = 2;
     */
    EXACT = 2
}
/**
 * Describes the enum bones.v1.Total.Kind.
 */
export declare const Total_KindSchema: GenEnum<Total_Kind>;
/**
 * Offset/limit pagination request.
 *
 * Defaults track the Rust crate's `PaginationParams::default()`:
 * limit = 20 (when 0), offset = 0.
 *
 *   message ListUsersRequest {
 *     bones.v1.OffsetPageRequest page = 1;
 *   }
 *
 * @generated from message bones.v1.OffsetPageRequest
 * @deprecated
 */
export type OffsetPageRequest = Message<"bones.v1.OffsetPageRequest"> & {
    /**
     * Max items the server should return on this page.
     * 0 means use the server default (20).
     *
     * @generated from field: uint64 limit = 1;
     */
    limit: bigint;
    /**
     * Number of items to skip before this page.
     *
     * @generated from field: uint64 offset = 2;
     */
    offset: bigint;
};
/**
 * Describes the message bones.v1.OffsetPageRequest.
 * Use `create(OffsetPageRequestSchema)` to create a new message.
 * @deprecated
 */
export declare const OffsetPageRequestSchema: GenMessage<OffsetPageRequest>;
/**
 * Offset/limit pagination response.
 *
 *   message ListUsersResponse {
 *     repeated User items = 1;
 *     bones.v1.OffsetPageResponse page = 2;
 *   }
 *
 * @generated from message bones.v1.OffsetPageResponse
 * @deprecated
 */
export type OffsetPageResponse = Message<"bones.v1.OffsetPageResponse"> & {
    /**
     * Total number of items across all pages.
     *
     * @generated from field: uint64 total_count = 1;
     */
    totalCount: bigint;
    /**
     * Whether more items exist beyond this page.
     *
     * @generated from field: bool has_more = 2;
     */
    hasMore: boolean;
    /**
     * Max items per page (echoes the requested or default limit).
     *
     * @generated from field: uint64 limit = 3;
     */
    limit: bigint;
    /**
     * Number of items skipped before this page.
     *
     * @generated from field: uint64 offset = 4;
     */
    offset: bigint;
    /**
     * Opaque revision of the listed collection as of this page, usable as an
     * ETag for conditional reads.
     *
     * @generated from field: string revision = 5;
     */
    revision: string;
};
/**
 * Describes the message bones.v1.OffsetPageResponse.
 * Use `create(OffsetPageResponseSchema)` to create a new message.
 * @deprecated
 */
export declare const OffsetPageResponseSchema: GenMessage<OffsetPageResponse>;
// ===== ./generated/bones/v1/plan_requirement_pb.d.ts =====
import type { GenEnum, GenFile, GenMessage } from "@bufbuild/protobuf/codegenv2";
import type { Message } from "@bufbuild/protobuf";
/**
 * Describes the file bones/v1/plan_requirement.proto.
 */
export declare const file_bones_v1_plan_requirement: GenFile;
/**
 * Why a product action is unavailable: the organization's plan lacks it. The
 * client turns it into a sentence and a link to the plans of `product_code`.
 *
 * It travels two ways in one shape: as an error detail beside `ErrorInfo`, whose
 * code stays the error's identity, on `FAILED_PRECONDITION` for NOT_INCLUDED and
 * `RESOURCE_EXHAUSTED` for LIMIT_REACHED; and as an optional field of a read
 * that says an action is unavailable, so the reason shows before the call. A
 * client never retries a refusal carrying it.
 *
 * Only a signed-in member of the organization whose plan is short receives it,
 * never an anonymous visitor nor another organization's guest. It never states a
 * payment, lapse or contract reason, and names no plan.
 *
 * @generated from message bones.v1.PlanRequirement
 */
export type PlanRequirement = Message<"bones.v1.PlanRequirement"> & {
    /**
     * The product as it is sold, e.g. `scheduling`. Lower-case letters, digits
     * and `-`, starting with a letter or digit, at most 128 characters.
     *
     * @generated from field: string product_code = 1;
     */
    productCode: string;
    /**
     * The product's own key for what is short, e.g. `custom_domain`. Lower-case
     * letters, digits, `.`, `_` and `-`, starting with a letter or digit, at
     * most 128 characters.
     *
     * @generated from field: string item = 2;
     */
    item: string;
    /**
     * Whether the item is not included or its limit is reached.
     *
     * @generated from field: bones.v1.PlanRequirementKind kind = 3;
     */
    kind: PlanRequirementKind;
    /**
     * For a reached limit, how much of the item is used.
     *
     * @generated from field: optional uint64 used = 4;
     */
    used?: bigint | undefined;
    /**
     * For a reached limit, how much of the item the plan allows.
     *
     * @generated from field: optional uint64 allowed = 5;
     */
    allowed?: bigint | undefined;
};
/**
 * Describes the message bones.v1.PlanRequirement.
 * Use `create(PlanRequirementSchema)` to create a new message.
 */
export declare const PlanRequirementSchema: GenMessage<PlanRequirement>;
/**
 * How the organization's plan is short of an item.
 *
 * @generated from enum bones.v1.PlanRequirementKind
 */
export declare enum PlanRequirementKind {
    /**
     * Not said. A requirement carrying it is treated as absent.
     *
     * @generated from enum value: PLAN_REQUIREMENT_KIND_UNSPECIFIED = 0;
     */
    UNSPECIFIED = 0,
    /**
     * The plan does not include the item.
     *
     * @generated from enum value: PLAN_REQUIREMENT_KIND_NOT_INCLUDED = 1;
     */
    NOT_INCLUDED = 1,
    /**
     * The plan includes the item and all it allows is used.
     *
     * @generated from enum value: PLAN_REQUIREMENT_KIND_LIMIT_REACHED = 2;
     */
    LIMIT_REACHED = 2
}
/**
 * Describes the enum bones.v1.PlanRequirementKind.
 */
export declare const PlanRequirementKindSchema: GenEnum<PlanRequirementKind>;
// ===== ./index.d.ts =====
export { BonesError, PageError, isCursorRejected, wireFactsLine, type BonesErrorInit, type CertificateFault, type ErrorArg, type HopHeader, type PageDetail, type PageErrorKind, type PresentedIdentity, type Violation, type WireErrorCode, type WireFacts, type WireStage } from "./errors.js";
export type { ListCall, Page, PagedList, PageOptions, Total } from "./list-call.js";
export { iterableOf, type ErrorMapper, type Handle } from "./iterable.js";
export { FormatErrorOptionError, makeErrorFormatter, type FormatErrorBinding, type FormatErrorOptions, type FormattableError, type FormattedError, type ResolveInput, type Resolved } from "./format-error.js";
export { JsSpanSink, callCtx, type CallCtx } from "./spans.js";
export { mapCallError } from "./call-error.js";
export * from "./codec.js";
export { sealRedacted, type RedactedMessage, type RedactionMember, type Redactions } from "./redact.js";
export * from "./session.js";
export { cookieJar } from "./cookie-jar.js";
export { lazyOnce, wasmInput } from "./loader.js";
// ===== ./iterable.d.ts =====
/** A Rust-side cursor over a sequence of messages, each delivered as its protobuf bytes. */
export interface Handle<Raw = Uint8Array> {
    /** The next message, or `undefined` when the sequence has ended. */
    next(): Promise<Raw | undefined>;
    /** Releases the Rust side, dropping anything it read ahead. */
    cancel(): void;
    /** The `traceparent` of the handle's open iteration span, or `undefined` when it is not recording. */
    span(): string | undefined;
}
/** What turns a handle's rejection into the error the caller sees. */
export type ErrorMapper = (rejection: unknown) => unknown;
/** A sequence that opens a fresh handle for every walk, such as a server stream. */
export declare function iterableOf<T, Raw = Uint8Array>(open: () => Handle<Raw>, decode: (raw: Raw) => T, mapError?: ErrorMapper): AsyncIterable<T>;
// ===== ./list-call.d.ts =====
import type { Span } from "@opentelemetry/api";
/** Options a caller passes to a list method. */
export interface PageOptions {
    pageSize?: number;
    prefetch?: 0 | 1;
    signal?: AbortSignal;
    cache?: "use" | "bypass";
}
export interface Total {
    readonly value: bigint;
    readonly kind: "estimate" | "exact";
}
export interface Page<T> {
    readonly items: readonly T[];
    readonly revision: string;
    readonly total?: Total;
    readonly fromCache: boolean;
    /** True exactly when the response carried a non-empty next cursor. */
    readonly hasNext: boolean;
}
/**
 * A list a caller can read page by page, item by item, or read the first page
 * of, with no way to abandon it from outside a walk.
 */
export interface PagedList<T> {
    pages(): AsyncIterable<Page<T>>;
    items(): AsyncIterable<T>;
    /** Every item of every page, in order; a failed page fails the whole read. */
    collectAll(): Promise<T[]>;
    /** Reads the first page alone and ends its walk. */
    firstPage(): Promise<Page<T>>;
    /**
     * The list reading `pages` ahead of the consumer: 0 reads only the pages
     * asked for, 1 reads one ahead. It wins over the `prefetch` the list was
     * called with. Use the returned value: it may be this list or another one.
     */
    withPrefetch(pages: 0 | 1): PagedList<T>;
    /** Active iteration span, usable by the UI for first-row measurements. */
    readonly span?: Span;
}
/**
 * The list a generated wrapper returns: one walk of the Rust core. Its
 * operations read, refuse and end the same walk, and every refusal
 * (`HANDLE_BUSY`, `CANCELED`, `READ_STARTED`) is the core's.
 */
export interface ListCall<T> extends PagedList<T> {
    withPrefetch(pages: 0 | 1): ListCall<T>;
    /**
     * The list starting at `from`, the cursor a former page named; empty = the
     * first page. A non-empty cursor neither reads nor writes the revision
     * cache. Once reading starts it changes nothing.
     */
    resumeAt(from: string): ListCall<T>;
    /** Abandons the list; idempotent. */
    cancel(): void;
}
// ===== ./loader.d.ts =====
/**
 * Starts something once, on first use. Concurrent callers share the one start.
 * A failed start is forgotten, so the next caller starts again.
 */
export declare function lazyOnce<T>(start: () => Promise<T>): () => Promise<T>;
/**
 * What the wasm module's initialiser takes for the module at `url`. A `file:`
 * module can only be reached from Node, so its bytes are read; any other
 * location is handed back for the initialiser to load.
 */
export declare function wasmInput(url: URL): Promise<URL | Uint8Array>;
// ===== ./node-exchange.d.ts =====
/** The slot the exchange is installed in; the core reads it on every call. */
export declare const EXCHANGE_SLOT: unique symbol;
/** PEM text the core supplies for one TLS connection. `cert` and `key` are null together. */
export interface TlsMaterial {
    /** The only trust of the connection; null means Node's default roots. */
    readonly ca: string | null;
    /** The chain presented to the peer, leaf first. */
    readonly cert: string | null;
    /** The private key of `cert` (PKCS8). */
    readonly key: string | null;
}
/** Where a request goes: a TCP endpoint (TLS when `tls` is set, else h2c) or a unix socket. */
export type ExchangeConnect = {
    readonly tcp: {
        readonly host: string;
        readonly port: number;
        /** The SNI name; not sent when `host` is an IP literal. */
        readonly servername: string;
        readonly tls: TlsMaterial | null;
    };
} | {
    readonly unix: string;
};
/**
 * The socket facts the exchange states of one attempt: on a rejection and on a
 * failed body stream's error as `wire`, and to `recordWire`. A member that is
 * not known is left out; `remoteAddress` and `remotePort` come together.
 */
export interface ExchangeWire {
    /** A `WireStage` name. */
    readonly stage: string;
    /** An IP literal without brackets. */
    readonly remoteAddress?: string;
    readonly remotePort?: number;
    readonly tlsVersion?: "TLSv1.2" | "TLSv1.3";
    readonly alpn?: string;
    /** The connection's cumulative total, once TCP connected. */
    readonly bytesWritten?: number;
    readonly bytesRead?: number;
    /** The RST_STREAM or GOAWAY error code. */
    readonly h2Code?: number;
    /** The stream closed with an error code that neither a GOAWAY nor this client's own close put there. */
    readonly streamReset?: true;
}
/** One request the core hands to the exchange. */
export interface ExchangeRequest {
    readonly connect: ExchangeConnect;
    /** Names the wasm module that built the request; generations are only compared within one owner. */
    readonly owner: string;
    /** 0 is a connection with no identity; every other value is the identity generation the request was minted under. */
    readonly generation: number;
    readonly method: string;
    /** Path and query. */
    readonly path: string;
    /** Lower-case names, no pseudo-headers. */
    readonly headers: ReadonlyArray<readonly [string, string]>;
    /** The names in `headers` the core marked sensitive: HPACK never indexes their values. */
    readonly sensitive?: readonly string[];
    readonly body: Uint8Array;
    readonly signal: AbortSignal;
    /**
     * Present for an in-fleet call: takes the verified peer chain (DER, leaf first)
     * and answers the reason the peer is refused, or undefined to admit it.
     */
    readonly peerAdmissible: ((chain: Uint8Array[]) => string | undefined) | null;
    /**
     * Present for an anchored call: takes the textual address a connection is made to and answers the
     * reason it is refused, or undefined to admit it. The exchange resolves the host itself, refuses
     * when any resolved address is refused, and fails the call with `code: "PEER_DESTINATION_REFUSED"`
     * before it connects. Such a call has a connect-time chain check only through `peerAdmissible`.
     */
    readonly destinationAdmissible: ((address: string) => string | undefined) | null;
    /**
     * Present for a call that wants the facts of an attempt the core abandons. The exchange calls it
     * synchronously before it tears the stream down: from the `signal`'s abort listener, and from the
     * body stream's `cancel()`. It is not called once the exchange ended.
     */
    readonly recordWire: ((wire: ExchangeWire) => void) | null;
    /**
     * Present for a pinned call: the SPIFFE IDs, sorted, one of which the peer must present. A session
     * serves only requests that state the same set.
     */
    readonly peers: readonly string[] | null;
    /**
     * A call nobody waits for: it never holds its session open for the process. A session it shares
     * with another call is still held while that call holds it.
     */
    readonly background: boolean;
}
/** What the exchange answers: the head, and the body bytes as the server sent them. */
export interface ExchangeResponse {
    readonly status: number;
    /** Lower-case names, no pseudo-headers. */
    readonly headers: Array<[string, string]>;
    readonly body: ReadableStream<Uint8Array>;
    /** The trailers, as `headers` states headers; empty until `body` has ended. */
    trailers(): Array<[string, string]>;
}
/** A connection {@link Exchange.sqlConnect} opened, opaque to the core. */
export type SqlConnection = Readonly<{
    label: string;
}>;
export interface SqlConnectOptions {
    readonly applicationName: string | null;
    readonly connectTimeoutMs: number | null;
    /** Names the connection in the line a lost connection writes to stderr. */
    readonly label: string;
}
/** Every cell is the Postgres text form of its value, or `null`. */
export interface SqlRows {
    readonly columns: string[];
    readonly rows: Array<Array<string | null>>;
    readonly affected: number | null;
}
/** The function installed in {@link EXCHANGE_SLOT}. */
export interface Exchange {
    (request: ExchangeRequest): Promise<ExchangeResponse>;
    /** The core asks for no more calls of `owner`: calls in flight finish, then its connections close. */
    release(owner: string): void;
    /** States that a session is kept per `peers` set; the core refuses a pinned call without it. */
    readonly keysPeers: true;
    /** The text of the file at `path`, or `null` when it is missing or unreadable. */
    readText(path: string): Promise<string | null>;
    /** The value of the environment variable `name`, or `null` when it is unset. */
    readEnv(name: string): string | null;
    /** Whether `path` is a unix socket; false when it cannot be told. */
    isSocket(path: string): Promise<boolean>;
    /**
     * Writes `line` to the unix socket at `path` over a connection of its own and
     * answers the text up to the first newline. `signal` ends the call and closes
     * the connection; how long to wait is the core's to say. Rejects with an error
     * whose `code` is `CONNECT`, `IO`, `TOO_LONG`, `CLOSED` or `ABORTED`.
     */
    unixLine(path: string, line: Uint8Array, maxLine: number, signal: AbortSignal): Promise<string>;
    /**
     * Opens a Postgres connection through the optional `pg` peer. Rejects with an
     * error whose `code` is the SQLSTATE of a server refusal, `UNAVAILABLE` when
     * `pg` cannot be loaded, or `CONNECT`.
     */
    sqlConnect(url: string, options: SqlConnectOptions): Promise<SqlConnection>;
    /**
     * Runs one statement on the connection. `signal` ends the call and closes the
     * connection. Rejects with an error whose `code` is the SQLSTATE of a server
     * refusal, `CLOSED`, `ABORTED` or `IO`.
     */
    sqlQuery(connection: SqlConnection, sql: string, params: ReadonlyArray<string | null>, signal: AbortSignal): Promise<SqlRows>;
    /** Ends the connection and answers the message of its first loss, or `null`. */
    sqlEnd(connection: SqlConnection): Promise<string | null>;
}
/** An exchange with its own session pool. */
export interface NodeExchange {
    readonly exchange: Exchange;
    /** Destroys every pooled session. */
    close(): void;
}
/** A fresh exchange with its own session pool. */
export declare function createNodeExchange(): NodeExchange;
/**
 * Installs one exchange in {@link EXCHANGE_SLOT}, read-only and permanent: the
 * property is neither writable nor configurable, so no later code in the
 * process can replace or remove the function every call crosses the process
 * boundary through. The first install wins; a second call finds the slot
 * defined, whatever it holds, and leaves it as it is.
 */
export declare function installNodeExchange(): void;
// ===== ./node.d.ts =====
import { cookieJar } from "./cookie-jar.js";
export * from "./index.js";
export { cookieJar };
export type { Exchange, ExchangeConnect, ExchangeRequest, ExchangeResponse, ExchangeWire, NodeExchange, TlsMaterial } from "./node-exchange.js";
// ===== ./redact.d.ts =====
/** One member of a message: its property, the property of the declared oneof that holds it, if one does, whether it is repeated or a map, and whether print leaves it out. */
export interface RedactionMember {
    readonly name: string;
    readonly oneof?: string;
    readonly shape?: "list" | "map";
    /** A redacted member that print leaves out instead of showing a placeholder. */
    readonly omit?: boolean;
}
/** The members of one message type that are redacted, and those that nest a message holding a redacted field. */
export interface RedactedMessage {
    readonly redacted?: readonly RedactionMember[];
    readonly nested?: readonly RedactionMember[];
}
/** By message type name, every type that holds a redacted field however deep. */
export type Redactions = Readonly<Record<string, RedactedMessage>>;
/**
 * Answers `message` itself, which `JSON.stringify` and Node's `util.inspect`
 * then print with every redacted field, here and in nested messages, replaced,
 * or left out where its member says `omit`.
 * `JSON.stringify` writes each `bigint` as its decimal string.
 * The hooks are not enumerable, so the binary encoding and equality are those
 * of the message without them, and every field still reads as its value. A
 * copy made by spreading the message does not carry them.
 */
export declare function sealRedacted<T>(table: Redactions, message: T): T;
// ===== ./session.d.ts =====
import { BonesError } from "./errors.js";
import type { JsSpanSink } from "./spans.js";
/** The boundary version this runtime speaks; a core built for another version refuses to construct a client. */
export declare const RUNTIME_BOUNDARY = 3;
/** What the host reads about the caller before every send. */
export interface Credential {
    readonly subject: string;
    readonly org: string;
    readonly headers: Readonly<Record<string, string>>;
}
/** What the core asks of the host's credential. */
export interface CredentialAsk {
    /** True when the server refused the credential last answered: answer a renewed one if there is one. */
    readonly refresh: boolean;
    /** Aborted when the call that waits for the answer ended before it arrived. */
    readonly signal: AbortSignal;
}
/** The member of a credential object of an SDK, which only its generated class declares. Registered, so two copies of the runtime agree on it. */
export declare const credentialAnswer: unique symbol;
/** The member through which a credential object answers the peers it may be sent to, as bytes the core decodes. */
export declare const credentialPeers: unique symbol;
/** An object of an SDK whose Rust core answers credential asks: the bytes of a `bones.sdk.v1.CredentialAnswer`, renewed first when `refresh` is true. */
export interface CredentialObject {
    [credentialAnswer](refresh: boolean, signal: AbortSignal): Promise<Uint8Array>;
    /** The bytes naming the peers; absent on an object that names none. */
    [credentialPeers]?(): Uint8Array;
}
/**
 * What a credential function throws to have its caller read `error`. The call
 * ends with it: nothing is sent, retried or renewed, and `onUnauthenticated` is
 * not called. Anything else the function throws is answered with a fixed
 * refusal, so none of its text reaches the caller. `error` is not changed.
 */
export declare function sourceRefusal(error: BonesError): Error;
/** How a client authenticates: explicitly anonymous, a credential answered whenever the core asks for it, or a credential object of an SDK. */
export type CredentialSource = "anonymous" | ((ask: CredentialAsk) => Promise<Credential>) | CredentialObject;
/** A synchronous key/value store the host owns; the core decides every key and value. */
export interface KeyValueStore {
    getItem(key: string): string | null;
    setItem(key: string, value: string): void;
    removeItem(key: string): void;
}
/** A broadcast channel of raw message bytes; the core decides the name and the messages. */
export interface SdkChannel {
    postMessage(message: Uint8Array): void;
    onmessage: ((message: Uint8Array) => void) | null;
    close(): void;
}
/**
 * The host I/O the core reaches through the call environment. An omitted member
 * takes the default of the entry the runtime was loaded through (the browser
 * entry supplies one in a Window or Worker); `null` removes the capability.
 */
export interface SdkHostIo {
    /** Default in a Window: `localStorage`. */
    readonly durableStore?: KeyValueStore | null;
    /** Default in a Window: `sessionStorage`. */
    readonly tabStore?: KeyValueStore | null;
    /** Default in a Window or Worker: `BroadcastChannel`. */
    readonly channel?: ((name: string) => SdkChannel) | null;
    /** Default in a Window: `visibilitychange` to visible, `resume` and `pageshow`. Returns the unsubscribe. */
    readonly onResume?: ((listener: () => void) => () => void) | null;
    /** Default in a Window: `location.assign`. */
    readonly navigate?: ((href: string) => void) | null;
}
/** The bytes of a session's cookie jar, as the core reads and writes them. Both members are synchronous. */
export interface SdkJarStore {
    load(): Uint8Array;
    store(bytes: Uint8Array): void;
}
/**
 * The cookies of a browser session held by a host that is not a browser, made
 * by `cookieJar` of the Node entry. Every client of a session that names it
 * calls as that one session, at the page origin of its base address.
 */
export interface SdkCookieJar {
    /** What the core keeps the session in. Its bytes are credentials. */
    readonly store: SdkJarStore;
    /** The page origin of the session; undefined until it was named or a client bound it. */
    readonly origin: string | undefined;
    /** The cookies held, with their values, which are credentials: what a test's browser loads to act as this session. */
    cookies(): ReadonlyArray<{
        readonly name: string;
        readonly value: string;
    }>;
}
/**
 * A certificate a host that is not a browser calls with. The core reads it,
 * refuses what is unusable and presents it only to a server `trustPem` vouches
 * for, in place of any other identity. A new certificate is a new session.
 */
export interface SdkClientIdentity {
    /** The PEM certificates of the caller, leaf first. */
    readonly chainPem: string;
    /** The PEM private key of the leaf. It is a credential. */
    readonly keyPem: string;
    /** The closed PEM CA set the server's certificate is verified against. */
    readonly trustPem: string;
    /** The SPIFFE IDs one of which the server must present; absent or empty, the server's name is verified. */
    readonly peerSpiffeIds?: readonly string[];
}
/**
 * The one server a host holding no certificate calls under Node, with the
 * `authorization` of its credential: the server's chain leads to `trustPem`.
 * With `serverSpiffeId`, its leaf carries exactly that ID, signed by a root of
 * `trustPem` directly or through intermediates that may vouch for it; the URL
 * host names nothing. With none, its
 * leaf names the URL host and no intermediate of the path names a SPIFFE ID. Only `https` to a workload of the fleet is reached. The path is verified with
 * Ed25519 and ECDSA P-256 with SHA-256 certificate signatures only. A new
 * anchor is a new session.
 */
export interface SdkServerTrust {
    /** The closed PEM CA set the server's certificate is verified against. */
    readonly trustPem: string;
    /** The SPIFFE ID of the server; with no such member, the server's name is verified. An empty ID and a member holding `undefined` are refused. */
    readonly serverSpiffeId?: string;
}
/** Installs the jar a {@link browserBffSession} of this entry holds. Only an entry that runs outside a browser calls it. */
export declare function installEntryCookieJar(jar: () => SdkCookieJar): void;
/** Makes {@link hostOf} refuse a session naming a cookie jar, a client identity or a server trust. Only the browser entry calls it: a browser keeps its own cookies and certificates and verifies its own servers. */
export declare function refuseNonBrowserMembers(): void;
/** The raw I/O an entry of the runtime supplies where the session names none. */
export type SdkHostIoDefaults = SdkHostIo;
/** Installs the defaults of this entry. Only an entry that runs in a browser calls it. */
export declare function installHostIoDefaults(defaults: SdkHostIoDefaults): void;
/** The caller's session: what every client of an SDK opened from it authenticates with. */
export interface SdkSession {
    /**
     * Reject, or answer no credential, once the session has ended (sign-out); the core then drops every page it held for this session.
     * A rejection the caller should read is thrown with {@link sourceRefusal}.
     */
    readonly credential: CredentialSource;
    /** Called when a server refused the credential as unauthenticated and a renewed one did not cure it. */
    readonly onUnauthenticated?: () => void;
    /** The host I/O of the core: stores, channel, resume signal and navigation. Omitted members take the entry's defaults. */
    readonly hostIo?: SdkHostIo;
    /** The browser session this host calls as, outside a browser. A client refuses a base address that is not at the jar's page origin. */
    readonly cookieJar?: SdkCookieJar;
    /** The certificate this host calls with, outside a browser. A client refuses a base address that is not `https`. */
    readonly clientIdentity?: SdkClientIdentity;
    /** The server this host calls with no certificate, outside a browser. Refused beside `clientIdentity` or `cookieJar`. A credential that names its peers opens, and every call of it is refused `failed_precondition` before it is sent. */
    readonly serverTrust?: SdkServerTrust;
    /**
     * The language tag the viewer wants answers in, asked once per call. Every client opened over this session sends it as
     * `accept-language`; no answer, or text that is not a language tag, sends none.
     */
    readonly locale?: () => string | null | undefined;
}
/** What a backend-for-frontend session takes besides its cookies. */
export type BrowserBffSessionOptions = Pick<SdkSession, "onUnauthenticated" | "hostIo" | "locale">;
/**
 * The session of a product served by its backend-for-frontend: no credential is
 * presented, the session cookie authenticates. In a browser the browser keeps
 * it and sends it; under Node each call of this holds a fresh cookie jar.
 */
export declare function browserBffSession(options?: BrowserBffSessionOptions): SdkSession;
/** The object the Rust core calls back into: the credential, the unauthenticated notice and the span sink. */
export interface SdkHost {
    readonly anonymous: boolean;
    /** Absent for an anonymous host. Answers the bytes of a `bones.sdk.v1.CredentialAnswer`. */
    readonly credential?: (refresh: boolean, signal: AbortSignal) => Promise<Uint8Array>;
    readonly unauthenticated: () => void;
    readonly start: (bytes: Uint8Array) => Uint8Array;
    readonly end: (bytes: Uint8Array) => void;
    /** Raw I/O for the core; absent when the host has none. */
    readonly durableStore: KeyValueStore | null;
    readonly tabStore: KeyValueStore | null;
    readonly channel: ((name: string) => SdkChannel) | null;
    readonly onResume: ((listener: () => void) => () => void) | null;
    readonly navigate: ((href: string) => void) | null;
    /** The bytes of the session's cookie jar; `null` when it names none. */
    readonly cookieJar: SdkJarStore | null;
    /** The certificate the session calls with, or the server trust it calls under with none; `null` when it names neither. */
    readonly clientIdentity: SdkClientIdentity | SdkServerTrust | null;
    /** The session's locale source; `null` when it names none. */
    readonly locale: (() => string | null | undefined) | null;
    /** The version of the SDK package the client is of; absent when it states none. */
    readonly sdkVersion?: string;
    /** The entry of the runtime the client runs in. */
    readonly sdkRuntime: "browser" | "node";
}
/**
 * The host object of one client built from `session`. It answers the core's
 * credential asks as `bones.sdk.v1.CredentialAnswer` bytes: the credential the
 * session answers, in full, every time. The host keeps no state between asks,
 * so one session may back any number of clients and an ask the core abandons
 * leaves nothing behind. Whether a refresh renewed anything is the core's to
 * decide, by comparing what it sent with what the refresh answered. Spans go
 * to `sink`. `sdkVersion` is the version of the SDK package the client is of,
 * which its calls report.
 */
export declare function hostOf(session: SdkSession, sink: JsSpanSink, sdkVersion?: string): SdkHost;
/** The origin of the page the code runs in, where a client's base address defaults to. */
export declare function pageOrigin(): string;
// ===== ./spans.d.ts =====
import type { Span, Tracer } from "@opentelemetry/api";
/** The per-call inputs the host hands the Rust core. */
export interface CallCtx {
    signal?: AbortSignal;
    traceparent?: string;
    tracestate?: string;
    baggage?: string;
}
/**
 * The call context for the active JavaScript trace: the W3C trace fields and
 * baggage the registered propagator writes for `context.active()`, plus the
 * caller's abort signal. Only the host can see the active context.
 */
export declare function callCtx(signal?: AbortSignal): CallCtx;
/** The live JavaScript OpenTelemetry spans of the Rust core's spans. */
export declare class JsSpanSink {
    #private;
    /**
     * Without a `tracer` each span is started on the tracer the global provider
     * gives at that moment, so a provider registered after this sink was built
     * (the wrapper builds its sink at module load) still receives the spans.
     */
    constructor(tracer?: Tracer);
    /**
     * Opens a span from the bytes of a `bones.sdk.v1.SpanStart` and answers the
     * bytes of a `SpanStarted`: the span's `traceparent`. A span that is not
     * recording is ended at once and answers `recording: false` with no
     * `traceparent`, so the core mints its own ids.
     */
    start(bytes: Uint8Array): Uint8Array;
    /** Ends the span `start` returned, from the bytes of a `bones.sdk.v1.SpanEnd`. An unknown `traceparent` is ignored. */
    end(bytes: Uint8Array): void;
    /** The open span for `traceparent`, if the core has not ended it. */
    lookup(traceparent: string): Span | undefined;
}
