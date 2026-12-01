// SPDX-License-Identifier: MIT
// Runs the golden segment expander of the generated host kit. sdk-call-run-kotlin
// compiles this file with the generated suite.
package com.brefwiz.apibones.testservice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class SegmentsTest {
    private fun read(json: String): String = Json.canonical(Segments.expand(Json.parse(json)))

    private fun golden(bounds: String): String = """{"items":[{"seq":$bounds}]}"""

    @Test
    fun segmentsExpandToIntegersTypedAsTheirBounds() {
        assertEquals("""{"items":[-1,0,1]}""", read(golden("[-1,1]")))
        assertEquals("""{"items":["9","10"]}""", read(golden("""["9","10"]""")))
        assertEquals("""{"items":[2],"ratio":1.5}""", read("""{"ratio":1.5,"items":[2e0]}"""))
    }

    @Test
    fun aMalformedSegmentIsRefused() {
        listOf(
            "[2,1]",
            "[1,1000001]",
            """[1,"2"]""",
            "[1]",
            "3",
            """["01","2"]""",
            """["-0","2"]""",
            """["1.0","2"]""",
            """["1e2","200"]""",
            """["9223372036854775808","9223372036854775808"]""",
            "[1.0,2]",
            "[1e0,2]",
            "[1,1e2]",
            "[-0,2]",
            "[1.5,2]",
            "[true,2]",
        ).forEach { bounds ->
            assertThrows(bounds, AssertionError::class.java) { read(golden(bounds)) }
        }
    }
}
