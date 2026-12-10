package com.gansxx.remotewindow

import com.gansxx.remotewindow.protocol.ClientMessage
import com.gansxx.remotewindow.protocol.HmacAuth
import com.gansxx.remotewindow.protocol.StreamConfig
import com.gansxx.remotewindow.protocol.WireCodec
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class RemoteProtocolTest {
    @Test
    fun bincodeGoldenVectorsMatchRustWireSpec() {
        val privacyOn = WireCodec.encodeClientMessage(ClientMessage.SetPrivacyScreen(true))
        assertArrayEquals(byteArrayOf(5, 0, 0, 0, 1), privacyOn)

        val lockWs = WireCodec.encodeClientMessage(ClientMessage.LockRemoteWorkstation)
        assertArrayEquals(byteArrayOf(6, 0, 0, 0), lockWs)

        val ping = WireCodec.encodeClientMessage(ClientMessage.Ping(seq = 1L, timestampMs = 2L))
        assertArrayEquals(
            byteArrayOf(
                3, 0, 0, 0,
                1, 0, 0, 0, 0, 0, 0, 0,
                2, 0, 0, 0, 0, 0, 0, 0,
            ),
            ping,
        )
    }

    @Test
    fun streamConfigSanitizesBounds() {
        val cfg = StreamConfig(jpegQuality = 5, targetFps = 120, scalePercent = 60, audioEnabled = true).sanitized()
        assertEquals(20, cfg.jpegQuality)
        assertEquals(60, cfg.targetFps)
        assertEquals(50, cfg.scalePercent)
        assertTrue(cfg.audioEnabled)
    }

    @Test
    fun hmacProduces32ByteResponse() {
        val nonce = ByteArray(32) { it.toByte() }
        val resp = HmacAuth.computeResponse("secret", nonce)
        assertEquals(32, resp.size)
    }
}
