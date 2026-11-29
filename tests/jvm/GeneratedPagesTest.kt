// SPDX-License-Identifier: MIT
// Unit tests of the list adapter in the generated Pages.kt over a scripted walk: an FfiListCall
// built with the constructor uniffi generates for fakes, so no walk of the core is behind it.

import bones.sdk.v1.Boundary
import com.brefwiz.apibones.testservice.ApiBonesError
import com.brefwiz.apibones.testservice.ListCall
import com.google.protobuf.InvalidProtocolBufferException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import uniffi.api_bones_sdk_ffi.FfiException
import uniffi.api_bones_sdk_ffi.FfiListCall
import uniffi.api_bones_sdk_ffi.NoHandle

/** Delivers the script in order and then the end of the walk; a Throwable is thrown. Counts `leave()`. */
private class ScriptedWalk(vararg script: Any) : FfiListCall(NoHandle) {
    private val script = ArrayDeque(script.toList())
    var leaves = 0
        private set

    override suspend fun next(): ByteArray? =
        when (val head = script.removeFirstOrNull()) {
            null -> null
            is Throwable -> throw head
            else -> head as ByteArray
        }

    override fun leave() {
        leaves += 1
    }
}

private val onePage: ByteArray = Boundary.Page.newBuilder().setRevision("r1").build().toByteArray()
private val undecodable = byteArrayOf(-1)

private fun listOver(walk: ScriptedWalk): ListCall<ByteArray> = ListCall(walk) { it }

class GeneratedPagesTest {
    @Test
    fun `a page of pages() that does not decode leaves the walk exactly once`() = runBlocking {
        val walk = ScriptedWalk(onePage, undecodable)
        assertFailsWith<InvalidProtocolBufferException> { listOver(walk).pages().toList() }
        assertEquals(1, walk.leaves)
    }

    @Test
    fun `a page of items() that does not decode leaves the walk exactly once`() = runBlocking {
        val walk = ScriptedWalk(undecodable)
        assertFailsWith<InvalidProtocolBufferException> { listOver(walk).items().toList() }
        assertEquals(1, walk.leaves)
    }

    @Test
    fun `a read refused HANDLE_BUSY does not leave the walk`() = runBlocking {
        val busy = Boundary.CallError.newBuilder().setEmitter("bones").setCode("HANDLE_BUSY").build()
        val walk = ScriptedWalk(FfiException.Call(busy.toByteArray()))
        val refused = assertFailsWith<ApiBonesError> { listOver(walk).pages().toList() }
        assertEquals("HANDLE_BUSY", refused.call.code)
        assertEquals(0, walk.leaves)
    }
}
