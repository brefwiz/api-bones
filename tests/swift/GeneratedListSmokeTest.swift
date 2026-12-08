// SPDX-License-Identifier: MIT
// Hand-written Swift host smoke: the generated package over the native library, against the
// real test service as its own process (numbers pages "1,2" then "3"). Each test names the
// scenario of tests/sdk-call/features/sdk_call.feature it smokes. Not generated tests: no
// SPEC surface, no SDKSpec parity-matrix cell and no case table of its own.

import ApiBonesTestService
import ApiBonesTestServiceFFI
import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
import SwiftProtobuf
import XCTest

private typealias Served = Contract_Sdk_V1_Number

private struct SmokeFailure: Error, CustomStringConvertible {
    let description: String
}

/// The test service process and its control endpoint for what it saw.
private final class ServedNumbers: @unchecked Sendable {
    private let child = Process()
    private let input = Pipe()
    let url: String
    private let control: String

    init() throws {
        guard let bin = ProcessInfo.processInfo.environment["TESTSERVICE_BIN"] else {
            throw SmokeFailure(description: "TESTSERVICE_BIN is not set")
        }
        let output = Pipe()
        child.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        child.arguments = ["node", bin]
        child.standardInput = input
        child.standardOutput = output
        // The server's per-request notes; no case here reads them.
        child.standardError = FileHandle.nullDevice
        try child.run()
        var line = Data()
        while !line.contains(UInt8(ascii: "\n")) {
            let chunk = output.fileHandleForReading.availableData
            if chunk.isEmpty {
                throw SmokeFailure(description: "the test service ended before it was ready")
            }
            line.append(chunk)
        }
        guard let ready = try JSONSerialization.jsonObject(with: line) as? [String: Any],
              let url = ready["url"] as? String,
              let control = ready["control"] as? String
        else {
            throw SmokeFailure(description: "the test service wrote no ready line")
        }
        self.url = url
        self.control = control
    }

    private func send(_ route: String, post body: String? = nil) async throws -> Data {
        var request = URLRequest(url: URL(string: control + route)!)
        if let body {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "content-type")
            request.httpBody = Data(body.utf8)
        }
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let status = (response as? HTTPURLResponse)?.statusCode, (200..<300).contains(status) else {
            throw SmokeFailure(description: "\(route) was refused: \(String(decoding: data, as: UTF8.self))")
        }
        return data
    }

    func reset() async throws {
        _ = try await send("/reset", post: "{}")
    }

    func configure(_ patch: String) async throws {
        _ = try await send("/configure", post: patch)
    }

    /// The `traceparent` of every request the server recorded, one per request.
    func traceparents() async throws -> [String] {
        let seen = try JSONSerialization.jsonObject(with: try await send("/seen"))
        guard let requests = seen as? [[String: Any]] else {
            throw SmokeFailure(description: "/seen answered no list of requests")
        }
        return requests.map { $0["traceparent"] as? String ?? "" }
    }

    /// The `baggage` header of every request the server recorded; nil where it carried none.
    func baggages() async throws -> [String?] {
        let seen = try JSONSerialization.jsonObject(with: try await send("/seen"))
        guard let requests = seen as? [[String: Any]] else {
            throw SmokeFailure(description: "/seen answered no list of requests")
        }
        return requests.map { $0["baggage"] as? String }
    }

    /// The process ends when its stdin closes.
    func close() {
        try? input.fileHandleForWriting.close()
        child.waitUntilExit()
    }
}

private final class SmokeHost: FfiHost, @unchecked Sendable {
    private let authorization = "Bearer \(UUID().uuidString)"

    func credential(refresh: Bool) throws -> Data {
        var credential = Bones_Sdk_V1_Credential()
        credential.subject = "smoke"
        credential.org = "smoke-org"
        credential.headers = ["authorization": authorization]
        var answer = Bones_Sdk_V1_CredentialAnswer()
        answer.credential = credential
        return try answer.serializedData()
    }

    func anonymous() -> Bool { false }

    func unauthenticated() {}

    func locale() -> String? { nil }

    func spanStart(start: Data) -> Data { Data() }

    func spanEnd(end: Data) {}
}

private func numbers(_ pages: [Page<Served>]) -> String {
    pages.flatMap { $0.items }.map { String($0.value) }.joined(separator: ",")
}

final class GeneratedListSmokeTest: XCTestCase {
    /// One service process for every case, started outside them; each case resets it.
    private static var started: Result<ServedNumbers, Error>?
    private var served: ServedNumbers!
    private var sdk: ApiBonesSdk!

    override class func setUp() {
        super.setUp()
        started = Result { try ServedNumbers() }
    }

    override class func tearDown() {
        try? started?.get().close()
        super.tearDown()
    }

    override func setUp() async throws {
        served = try XCTUnwrap(Self.started).get()
        try await served.reset()
        try await served.configure(#"{"pages":[[1,2],[3]]}"#)
        sdk = try ApiBonesSdk(baseUrl: served.url, host: SmokeHost())
    }

    private func assertRequests(_ count: Int, file: StaticString = #filePath, line: UInt = #line) async throws {
        var polls = 0
        while try await served.traceparents().count < count {
            polls += 1
            if polls > 200 {
                throw SmokeFailure(description: "timed out waiting until the server saw \(count) requests")
            }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        // A request sent in error is given time to arrive before the count is read.
        try await Task.sleep(nanoseconds: 200_000_000)
        let seen = try await served.traceparents().count
        XCTAssertEqual(seen, count, file: file, line: line)
    }

    /// The call error `call` throws, which must carry `code`.
    @discardableResult
    private func assertRefused(
        _ code: String,
        file: StaticString = #filePath,
        line: UInt = #line,
        _ call: () async throws -> Void
    ) async throws -> Bones_Sdk_V1_CallError {
        do {
            try await call()
        } catch ApiBonesError.call(let error, _) {
            XCTAssertEqual(error.code, code, file: file, line: line)
            return error
        }
        throw SmokeFailure(description: "\(file):\(line): the call was not refused as \(code)")
    }

    /// The first item of a walk by items; returning drops the sequence, which leaves the walk.
    private func firstItem(of list: ListCall<Served>) async throws -> Served? {
        for try await item in list.items() {
            return item
        }
        return nil
    }

    // Scenario: The first page of a list left early by its items is refused as CANCELED
    func testTheFirstPageOfAListLeftEarlyByItsItemsIsRefusedAsCanceled() async throws {
        let list = sdk.numbersClient.list(prefetch: 0)
        let first = try await firstItem(of: list)
        XCTAssertEqual(first?.value, 1)
        let after = try await list.next()
        XCTAssertNil(after)
        try await assertRefused("CANCELED") { _ = try await list.firstPage() }
        try await assertRequests(1)
    }

    // Scenario: The first page of a list asked to fetch ahead is still read alone
    func testTheFirstPageOfAListAskedToFetchAheadIsStillReadAlone() async throws {
        let list = sdk.numbersClient.list(prefetch: 1).withPrefetch(1)
        let page = try await list.firstPage()
        XCTAssertEqual(numbers([page]), "1,2")
        XCTAssertTrue(page.hasNext)
        let after = try await list.next()
        XCTAssertNil(after)
        try await assertRequests(1)
    }

    // Scenario: A list asked to fetch ahead overrides the call that chose not to
    func testAListAskedToFetchAheadOverridesTheCallThatChoseNotTo() async throws {
        try await assertHeldPage(opened: 0, asked: 1, requests: 2)
    }

    // Scenario: A list asked not to fetch ahead overrides the call that chose to
    func testAListAskedNotToFetchAheadOverridesTheCallThatChoseTo() async throws {
        try await assertHeldPage(opened: 1, asked: 0, requests: 1)
    }

    private func assertHeldPage(opened: UInt8, asked: UInt8, requests: Int) async throws {
        let list = sdk.numbersClient.list(prefetch: opened)
        XCTAssertTrue(list.withPrefetch(asked) === list, "withPrefetch answers the same list")
        let page = try await list.next()
        XCTAssertEqual(numbers([try XCTUnwrap(page)]), "1,2")
        try await assertRequests(requests)
        list.cancel()
    }

    // Scenario: Every page of a list opened inside a caller trace continues that trace
    func testEveryPageOfAListOpenedInsideACallerTraceContinuesThatTrace() async throws {
        let traceId = "0af7651916cd43dd8448eb211c80319c"
        let spanId = "b7ad6b7169203331"
        let list = sdk.numbersClient.list(trace: CallTrace(traceparent: "00-\(traceId)-\(spanId)-01"))
        var pages: [Page<Served>] = []
        for try await page in list.pages() {
            pages.append(page)
        }
        XCTAssertEqual(numbers(pages), "1,2,3")
        try await assertRequests(2)
        for traceparent in try await served.traceparents() {
            let parts = traceparent.split(separator: "-").map(String.init)
            XCTAssertEqual(Array(parts.prefix(2)), ["00", traceId], traceparent)
            let span = parts.count > 2 ? parts[2] : ""
            XCTAssertNotNil(span.range(of: "^[0-9a-f]{16}$", options: .regularExpression), traceparent)
            XCTAssertNotEqual(span, spanId, traceparent)
        }
    }

    // Scenario: A malformed baggage entry is dropped whole and the call succeeds
    func testAMalformedBaggageEntryIsDroppedWholeAndTheCallSucceeds() async throws {
        try await served.configure(#"{"widgets":{"w1":"Anvil"}}"#)
        let trace = CallTrace(baggage: "userId=alice,bad key=2,isProduction=false")
        let widget = try await sdk.widgetsClient.getWidget(id: "w1", trace: trace)
        XCTAssertEqual(widget.name, "Anvil")
        let seen = try await served.baggages()
        XCTAssertEqual(seen, ["userId=alice,isProduction=false"])
        XCTAssertEqual(
            String(describing: trace),
            #"CallTrace(traceparent: nil, tracestate: nil, baggage: ["userId", "isProduction"])"#)
    }

    // Scenario: The first page of a list walked by its pages to the end is refused as READ_STARTED
    func testTheFirstPageOfAListWalkedByItsPagesToTheEndIsRefusedAsReadStarted() async throws {
        let list = sdk.numbersClient.list(prefetch: 0)
        var pages: [Page<Served>] = []
        for try await page in list.pages() {
            pages.append(page)
        }
        XCTAssertEqual(numbers(pages), "1,2,3")
        try await assertRefused("READ_STARTED") { _ = try await list.firstPage() }
        try await assertRequests(2)
    }

    // Scenario: The first page of a list whose walk by pages was refused is refused as READ_STARTED
    func testTheFirstPageOfAListWhoseWalkByPagesWasRefusedIsRefusedAsReadStarted() async throws {
        try await served.configure(#"{"expireAtPage":{"page":1,"count":1}}"#)
        let list = sdk.numbersClient.list(prefetch: 0)
        var delivered: [Page<Served>] = []
        let refusal = try await assertRefused("CURSOR_EXPIRED") {
            for try await page in list.pages() {
                delivered.append(page)
            }
        }
        XCTAssertEqual(refusal.page.kind, .cursorExpired)
        XCTAssertEqual(refusal.page.deliveredPages, 1)
        XCTAssertEqual(numbers(delivered), "1,2")
        try await assertRefused("READ_STARTED") { _ = try await list.firstPage() }
        try await assertRequests(2)
    }
}
