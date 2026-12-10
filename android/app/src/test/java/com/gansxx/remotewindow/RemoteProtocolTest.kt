package com.gansxx.remotewindow

import com.gansxx.remotewindow.protocol.FecFrameReassembler
import com.gansxx.remotewindow.protocol.HmacAuth
import com.gansxx.remotewindow.protocol.ImaAdpcmDecoder
import com.gansxx.remotewindow.protocol.MouseRelEntry
import com.gansxx.remotewindow.protocol.UdpPacket
import com.gansxx.remotewindow.protocol.UdpPayload
import com.gansxx.remotewindow.protocol.UdpWireCodec
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RemoteProtocolTest {
    @Test
    fun udpMouseAbsGoldenVectorMatchesRust() {
        val pkt = UdpPacket(
            flags = 0,
            sessionId = 0x11223344L,
            seq = 7L,
            payload = UdpPayload.MouseAbs(nx = 32768, ny = 16384),
        )
        val encoded = UdpWireCodec.encodePacket(pkt)
        assertArrayEquals(
            byteArrayOf(
                0x44, 0x00,
                0x44, 0x33, 0x22, 0x11,
                0x07, 0x00, 0x00, 0x00,
                0x00, 0x80.toByte(),
                0x00, 0x40,
            ),
            encoded,
        )
        val decoded = UdpWireCodec.decodePacket(encoded)
        assertEquals(pkt, decoded)
    }

    @Test
    fun mouseRelAndFeedbackRoundtrip() {
        val rel = UdpWireCodec.encodePacket(
            UdpPacket(
                sessionId = 42L,
                seq = 99L,
                payload = UdpPayload.MouseRel(
                    listOf(
                        MouseRelEntry(98L, -12, 5),
                        MouseRelEntry(99L, 24, -10),
                    )
                ),
            )
        )
        assertEquals(10 + 1 + 16, rel.size)

        val fb = UdpPacket(
            sessionId = 42L,
            seq = 10L,
            payload = UdpPayload.Feedback(15, 25, 3, 2400, 30, true),
        )
        val fbBytes = UdpWireCodec.encodePacket(fb)
        assertEquals(20, fbBytes.size)
        assertEquals(fb, UdpWireCodec.decodePacket(fbBytes))
    }

    @Test
    fun xorFecRecoversDroppedShard() {
        val s0 = byteArrayOf(0x10, 0x22, 0x33, 0x44)
        val s1 = byteArrayOf(0x55, 0x66, 0x77, 0x88.toByte())
        val parity = ByteArray(4) { i -> (s0[i].toInt() xor s1[i].toInt()).toByte() }

        val r = FecFrameReassembler()
        r.pushShard(1L, UdpPayload.VideoShard(0, 2, 1, 2, s0))
        // Drop shard 1, feed parity!
        val res = r.pushShard(1L, UdpPayload.VideoShard(2, 2, 1, 2, parity))
        assertNotNull(res.completed)
        assertArrayEquals(s0 + s1, res.completed!!.second)
        assertEquals(1L, r.fecRecoveredShards)
    }

    @Test
    fun imaAdpcmDecoderProducesExpectedStereoPcmLength() {
        // 6-byte header + 3 packed nibble frames -> 4 stereo frames = 16 PCM bytes
        val encoded = byteArrayOf(0, 0, 0, 0, 0, 0, 0x21, 0x43, 0x65)
        val pcm = ImaAdpcmDecoder.decodeStereo(encoded, 4)
        assertEquals(16, pcm.size)
        assertTrue(HmacAuth.computeResponse("abc", ByteArray(32)).size == 32)
    }
}
