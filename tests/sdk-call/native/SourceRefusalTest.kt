// SPDX-License-Identifier: MIT
// Runs the Kotlin `sourceRefusal` helper through the packaged wrapper and its
// native library. sdk-call-run-kotlin compiles this file with the generated
// suite.
package com.brefwiz.apibones.testservice

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import uniffi.api_bones_sdk_ffi.FfiHost

class SourceRefusalTest {
    private class RefusingHost : FfiHost {
        @Volatile
        var renewals = 0

        @Volatile
        var ended = 0

        override fun credential(refresh: Boolean): ByteArray {
            if (refresh) renewals += 1
            return sourceRefusal("SESSION_ENDED", "widgets", "UNAUTHORIZED", "unauthenticated", "enter your code")
        }

        override fun anonymous(): Boolean = false

        override fun unauthenticated() {
            ended += 1
        }

        override fun locale(): String? = null

        override fun spanStart(start: ByteArray): ByteArray = ByteArray(0)

        override fun spanEnd(end: ByteArray) = Unit
    }

    @Test
    fun aRefusalTheHostStatesReachesTheCaller() {
        val host = RefusingHost()
        // The refused call sends nothing, so no server listens here.
        val widgets = ApiBonesSdk("http://127.0.0.1:1", host).widgetsClient

        val refused = assertThrows(ApiBonesError::class.java) {
            runBlocking { widgets.getWidget("w1") }
        }

        assertEquals("SESSION_ENDED", refused.call.code)
        assertEquals("unauthenticated", refused.call.connectCode)
        assertEquals("enter your code", refused.call.message)
        assertEquals(0, host.renewals)
        assertEquals(0, host.ended)
    }
}
