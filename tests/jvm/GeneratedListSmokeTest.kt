// SPDX-License-Identifier: MIT
// Hand-written Kotlin host smoke: the generated package over the native library, against the
// real test service as its own process (numbers pages "1,2" then "3"). Each test is named
// after the scenario of tests/sdk-call/features/sdk_call.feature it smokes. Not generated
// tests: no SPEC surface, no SDKSpec parity-matrix cell and no case table of its own.

import bones.sdk.v1.Boundary
import com.brefwiz.apibones.testservice.ApiBonesError
import com.brefwiz.apibones.testservice.ApiBonesSdk
import com.brefwiz.apibones.testservice.CallTrace
import com.brefwiz.apibones.testservice.ListCall
import com.brefwiz.apibones.testservice.Page
import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.util.UUID
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue
import kotlin.test.fail
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.api_bones_sdk_ffi.FfiHost

private typealias Served = contract.sdk.v1.Numbers.Number

/** The test service process: its control endpoint for what it saw, its stderr for what it decided. */
private class ServedNumbers : AutoCloseable {
    private val child = ProcessBuilder("node", System.getProperty("testservice.bin")).start()
    private val http = HttpClient.newHttpClient()
    private val notes = CopyOnWriteArrayList<String>()
    val url: String
    private val control: String

    init {
        thread(isDaemon = true) {
            child.errorStream.bufferedReader().forEachLine { line ->
                if (line.startsWith("sdk-call-server ")) notes.add(line) else System.err.println(line)
            }
        }
        val ready = CompletableFuture<String>()
        thread(isDaemon = true) {
            child.inputStream.bufferedReader().forEachLine { line ->
                if (line.contains("\"ready\":true")) ready.complete(line)
            }
            ready.completeExceptionally(IllegalStateException("the test service ended before it was ready"))
        }
        val line = ready.get(30, TimeUnit.SECONDS)
        url = field(line, "url").single()
        control = field(line, "control").single()
    }

    private fun field(json: String, name: String): List<String> =
        Regex("\"$name\":\"([^\"]*)\"").findAll(json).map { it.groupValues[1] }.toList()

    private fun send(request: HttpRequest.Builder): String {
        val response = http.send(request.build(), HttpResponse.BodyHandlers.ofString())
        check(response.statusCode() in 200..299) { response.body() }
        return response.body()
    }

    fun configure(patch: String) {
        send(
            HttpRequest.newBuilder(URI("$control/configure"))
                .header("content-type", "application/json")
                .POST(HttpRequest.BodyPublishers.ofString(patch)),
        )
    }

    /** The `traceparent` of every request the server recorded, one per request. */
    fun traceparents(): List<String> =
        field(send(HttpRequest.newBuilder(URI("$control/seen")).GET()), "traceparent")

    fun noted(event: String, cursor: String): Boolean =
        notes.any { event in field(it, "event") && cursor in field(it, "cursor") }

    override fun close() {
        child.outputStream.close()
        if (!child.waitFor(5, TimeUnit.SECONDS)) child.destroyForcibly().waitFor()
    }
}

private object SmokeHost : FfiHost {
    private val authorization = "Bearer ${UUID.randomUUID()}"

    override fun credential(refresh: Boolean): ByteArray =
        Boundary.CredentialAnswer.newBuilder()
            .setCredential(
                Boundary.Credential.newBuilder()
                    .setSubject("smoke")
                    .setOrg("smoke-org")
                    .putHeaders("authorization", authorization),
            )
            .build()
            .toByteArray()

    override fun anonymous(): Boolean = false

    override fun unauthenticated() {}

    override fun locale(): String? = null

    override fun spanStart(start: ByteArray): ByteArray = ByteArray(0)

    override fun spanEnd(end: ByteArray) {}
}

private fun numbers(pages: List<Page<Served>>): String =
    pages.flatMap { it.items }.joinToString(",") { it.value.toString() }

class GeneratedListSmokeTest {
    private lateinit var served: ServedNumbers
    private lateinit var sdk: ApiBonesSdk

    @BeforeTest
    fun open() {
        served = ServedNumbers()
        served.configure("""{"pages":[[1,2],[3]]}""")
        sdk = ApiBonesSdk(served.url, SmokeHost)
    }

    @AfterTest
    fun close() = served.close()

    private fun scenario(body: suspend CoroutineScope.() -> Unit): Unit =
        runBlocking { withTimeout(20_000) { body() } }

    private suspend fun until(what: String, met: () -> Boolean) {
        withTimeoutOrNull(4_000) {
            while (!met()) delay(10)
            true
        } ?: fail("timed out waiting until $what")
    }

    private suspend fun assertRequests(count: Int) {
        until("the server saw $count requests") { served.traceparents().size >= count }
        // A request sent in error is given time to arrive before the count is read.
        delay(250)
        assertEquals(count, served.traceparents().size)
    }

    private suspend fun assertRefused(code: String, call: suspend () -> Unit): ApiBonesError {
        val refusal = assertFailsWith<ApiBonesError> { call() }
        assertEquals(code, refusal.call.code)
        return refusal
    }

    private suspend fun ListCall<Served>.read(): Page<Served> = checkNotNull(next()) { "the list ended" }

    /** What every case that abandons the read of cursor `c1` ends with. */
    private suspend fun assertAbandoned(list: ListCall<Served>) {
        assertNull(list.next())
        assertEquals(emptyList(), list.pages().toList())
        assertRefused("CANCELED") { list.firstPage() }
        until("the server saw cursor c1 aborted") { served.noted("list-aborted", "c1") }
        assertTrue(!served.noted("list", "c1"), "the server answered the aborted request")
        assertRequests(2)
    }

    @Test
    fun `A list cancelled while a page is pending abandons that request at the server`() = scenario {
        val list = sdk.numbersClient.list(prefetch = 0u)
        val first = list.read()
        served.configure("""{"pageDelayMs":30000}""")
        val pending = async(start = CoroutineStart.UNDISPATCHED) { runCatching { list.next() } }
        until("the second page is asked for") { served.traceparents().size == 2 }
        list.cancel()
        list.cancel()
        val refusal = assertIs<ApiBonesError>(pending.await().exceptionOrNull())
        assertEquals("CANCELED", refusal.call.code)
        assertEquals("1,2", numbers(listOf(first)))
        assertAbandoned(list)
    }

    /** Cancelling the coroutine suspended in a read is Kotlin's form of cancel. */
    @Test
    fun `A list cancelled while a page is pending abandons that request at the server, by coroutine`() = scenario {
        val list = sdk.numbersClient.list(prefetch = 0u)
        val delivered = CopyOnWriteArrayList<Page<Served>>()
        val walk = launch {
            list.pages().collect { page ->
                served.configure("""{"pageDelayMs":30000}""")
                delivered.add(page)
            }
        }
        until("the second page is asked for") { served.traceparents().size == 2 }
        walk.cancelAndJoin()
        assertTrue(walk.isCancelled)
        assertEquals("1,2", numbers(delivered))
        assertAbandoned(list)
    }

    @Test
    fun `The first page of a list left early by its items is refused as CANCELED`() = scenario {
        val list = sdk.numbersClient.list(prefetch = 0u)
        assertEquals(1, list.items().first().value)
        assertNull(list.next())
        assertRefused("CANCELED") { list.firstPage() }
        assertRequests(1)
    }

    @Test
    fun `The first page of a list asked to fetch ahead is still read alone`() = scenario {
        val list = sdk.numbersClient.list(prefetch = 1u).withPrefetch(1u)
        val page = list.firstPage()
        assertEquals("1,2", numbers(listOf(page)))
        assertTrue(page.hasNext)
        assertNull(list.next())
        assertRequests(1)
    }

    @Test
    fun `A list asked to fetch ahead overrides the call that chose not to`() =
        scenario { assertHeldPage(opened = 0u, asked = 1u, requests = 2) }

    @Test
    fun `A list asked not to fetch ahead overrides the call that chose to`() =
        scenario { assertHeldPage(opened = 1u, asked = 0u, requests = 1) }

    private suspend fun assertHeldPage(opened: UInt, asked: UInt, requests: Int) {
        val list = sdk.numbersClient.list(prefetch = opened)
        assertSame(list, list.withPrefetch(asked), "withPrefetch answers the same list")
        assertEquals("1,2", numbers(listOf(list.read())))
        assertRequests(requests)
        list.cancel()
    }

    @Test
    fun `Every page of a list opened inside a caller trace continues that trace`() = scenario {
        val traceId = "0af7651916cd43dd8448eb211c80319c"
        val spanId = "b7ad6b7169203331"
        val list = sdk.numbersClient.list(trace = CallTrace("00-$traceId-$spanId-01"))
        assertEquals("1,2,3", numbers(list.pages().toList()))
        assertRequests(2)
        for (traceparent in served.traceparents()) {
            val parts = traceparent.split("-")
            assertEquals(listOf("00", traceId), parts.take(2), traceparent)
            assertTrue(Regex("[0-9a-f]{16}").matches(parts[2]), traceparent)
            assertNotEquals(spanId, parts[2], traceparent)
        }
    }

    @Test
    fun `The first page of a list walked by its pages to the end is refused as READ_STARTED`() = scenario {
        val list = sdk.numbersClient.list()
        assertEquals("1,2,3", numbers(list.pages().toList()))
        assertRefused("READ_STARTED") { list.firstPage() }
        assertRequests(2)
    }

    @Test
    fun `The first page of a list whose walk by pages was refused is refused as READ_STARTED`() = scenario {
        served.configure("""{"expireAtPage":{"page":1,"count":1}}""")
        val list = sdk.numbersClient.list(prefetch = 0u)
        val delivered = mutableListOf<Page<Served>>()
        val refusal = assertRefused("CURSOR_EXPIRED") { list.pages().collect { delivered.add(it) } }
        assertIs<ApiBonesError.ListFailed>(refusal)
        assertEquals(Boundary.PageFailure.Kind.KIND_CURSOR_EXPIRED, refusal.call.page.kind)
        assertEquals(1, refusal.call.page.deliveredPages)
        assertEquals("1,2", numbers(delivered))
        assertRefused("READ_STARTED") { list.firstPage() }
        assertRequests(2)
    }
}
