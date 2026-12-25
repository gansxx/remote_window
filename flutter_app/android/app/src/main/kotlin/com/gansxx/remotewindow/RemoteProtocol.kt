package com.gansxx.remotewindow

import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.math.roundToInt

const val PROTOCOL_VERSION: Int = 4
const val DEFAULT_PORT: Int = 33990
const val MAX_MESSAGE_SIZE: Int = 16 * 1024 * 1024
const val MAX_TCP_FRAME_BYTES: Int = 2 * 1024 * 1024
const val MAX_CLIPBOARD_BYTES: Int = 64 * 1024
const val CLIPBOARD_CHUNK_BYTES: Int = 960

const val AUDIO_CODEC_PCM16: Int = 0
const val AUDIO_CODEC_ADPCM: Int = 1

const val FRAME_KIND_KEYFRAME: Int = 0
const val FRAME_KIND_DIRTY_RECT: Int = 1
const val FRAME_KIND_H264_IDR: Int = 2
const val FRAME_KIND_H264_INTER: Int = 3

const val UDP_FLAG_SUPPORT_H264: Int = 0x01

const val ACK_CHANNEL_INPUT: Int = 0
const val ACK_CHANNEL_CONTROL: Int = 1

data class StreamConfig(
    val jpegQuality: Int = 70,
    val targetFps: Int = 30,
    val scalePercent: Int = 100,
    val audioEnabled: Boolean = true,
) {
    fun sanitized(): StreamConfig {
        val q = jpegQuality.coerceIn(20, 95)
        val fps = targetFps.coerceIn(5, 60)
        val scale = when {
            scalePercent <= 62 -> 50
            scalePercent <= 87 -> 75
            else -> 100
        }
        return StreamConfig(q, fps, scale, audioEnabled)
    }
}

enum class MouseBtn(val wireId: Int) {
    Left(0),
    Right(1),
    Middle(2);

    companion object {
        fun fromWire(v: Int): MouseBtn = when (v) {
            1 -> Right
            2 -> Middle
            else -> Left
        }
    }
}

sealed interface InputEvent {
    data class MouseMove(val x: Float, val y: Float) : InputEvent
    data class MouseMoveRel(val dx: Int, val dy: Int) : InputEvent
    data class MouseButton(val button: MouseBtn, val pressed: Boolean) : InputEvent
    data class MouseWheel(val deltaX: Float, val deltaY: Float) : InputEvent
    data class Key(val vk: Int, val pressed: Boolean) : InputEvent
    data object ReleaseAllKeys : InputEvent
}

sealed interface AuthKind {
    data object Password : AuthKind
    data class TrustedToken(val clientId: String) : AuthKind
}

sealed interface ControlCmd {
    data class UpdateConfig(val config: StreamConfig) : ControlCmd
    data class SetPrivacyScreen(val enabled: Boolean) : ControlCmd
    data object LockRemoteWorkstation : ControlCmd
    data object Disconnect : ControlCmd
    data class PrivacyScreenState(val enabled: Boolean) : ControlCmd
    data class Notice(val text: String) : ControlCmd
    data object RequestKeyframe : ControlCmd
    data class ClipboardChunk(
        val transferId: Long,
        val chunkIdx: Int,
        val totalChunks: Int,
        val data: ByteArray,
    ) : ControlCmd
}

data class MouseRelEntry(val moveSeq: Long, val dx: Short, val dy: Short)

sealed interface UdpPayload {
    data class AuthHello(
        val protoVer: Int,
        val probeOnly: Boolean,
        val clientNonce: ByteArray,
    ) : UdpPayload

    data class AuthChallenge(
        val protoVer: Int,
        val probeOnly: Boolean,
        val nonce: ByteArray,
        val screenW: Int,
        val screenH: Int,
        val hostName: String,
    ) : UdpPayload

    data class AuthResponse(
        val protoVer: Int,
        val authKind: AuthKind,
        val initialConfig: StreamConfig,
        val response: ByteArray,
        val clientId: String,
        val clientName: String,
    ) : UdpPayload

    data class AuthResult(
        val ok: Boolean,
        val reason: String?,
        val issuedTrustToken: String?,
    ) : UdpPayload

    data class MouseAbs(val nx: Int, val ny: Int) : UdpPayload
    data class MouseRel(val deltas: List<MouseRelEntry>) : UdpPayload
    data class InputReliable(val event: InputEvent) : UdpPayload
    data class Ack(val channel: Int, val ackSeq: Long, val ackMask: Long) : UdpPayload
    data class Control(val cmd: ControlCmd) : UdpPayload
    data class Ping(val timestampMs: Long) : UdpPayload
    data class Pong(val timestampMs: Long) : UdpPayload
    data class Feedback(
        val rttMs: Int,
        val lossPermille: Int,
        val jitterMs: Int,
        val recvKbps: Int,
        val decodedFps: Int,
        val needKeyframe: Boolean,
    ) : UdpPayload

    data class AudioPacket(
        val sampleRate: Int,
        val channels: Int,
        val codec: Int,
        val sampleFrames: Int,
        val payload: ByteArray,
    ) : UdpPayload

    data class VideoShard(
        val shardIdx: Int,
        val dataShards: Int,
        val parityShards: Int,
        val fecGroupSize: Int,
        val data: ByteArray,
    ) : UdpPayload

    data class VideoNack(
        val frameSeq: Long,
        val missingShards: List<Int>,
    ) : UdpPayload

    fun typeId(): Int = when (this) {
        is AuthHello -> 0x0
        is AuthChallenge -> 0x1
        is AuthResponse -> 0x2
        is AuthResult -> 0x3
        is MouseAbs -> 0x4
        is MouseRel -> 0x5
        is InputReliable -> 0x6
        is Ack -> 0x7
        is Control -> 0x8
        is Ping -> 0x9
        is Pong -> 0xA
        is Feedback -> 0xB
        is AudioPacket -> 0xC
        is VideoShard -> 0xD
        is VideoNack -> 0xE
    }
}

data class UdpPacket(
    val flags: Int = 0,
    val sessionId: Long = 0L,
    val seq: Long = 0L,
    val payload: UdpPayload,
)

data class DecodedVideoPayload(
    val frameKind: Int,
    val effectiveQuality: Int,
    val captureWidth: Int,
    val captureHeight: Int,
    val encodedWidth: Int,
    val encodedHeight: Int,
    val rectX: Int,
    val rectY: Int,
    val rectW: Int,
    val rectH: Int,
    val data: ByteArray,
)

object HmacAuth {
    fun computeResponse(secret: String, nonce: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(secret.toByteArray(Charsets.UTF_8), "HmacSHA256"))
        return mac.doFinal(nonce)
    }
}

object ImaAdpcmDecoder {
    private val STEP_TABLE = intArrayOf(
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
        73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
        494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
        2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
        10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
    )
    private val INDEX_TABLE = intArrayOf(-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8)

    fun decodeStereo(adpcm: ByteArray, expectedFrames: Int): ByteArray {
        if (adpcm.size < 6) return ByteArray(0)
        var predL = ((adpcm[0].toInt() and 0xFF) or (adpcm[1].toInt() shl 8)).toShort().toInt()
        var idxL = (adpcm[2].toInt() and 0xFF).coerceIn(0, 88)
        var predR = ((adpcm[3].toInt() and 0xFF) or (adpcm[4].toInt() shl 8)).toShort().toInt()
        var idxR = (adpcm[5].toInt() and 0xFF).coerceIn(0, 88)

        val maxBody = adpcm.size - 6
        val bodyFrames = if (expectedFrames > 0) (expectedFrames - 1).coerceAtLeast(0).coerceAtMost(maxBody) else maxBody
        val out = ByteArray((1 + bodyFrames) * 4)
        out[0] = (predL and 0xFF).toByte()
        out[1] = ((predL ushr 8) and 0xFF).toByte()
        out[2] = (predR and 0xFF).toByte()
        out[3] = ((predR ushr 8) and 0xFF).toByte()

        var outPos = 4
        for (i in 0 until bodyFrames) {
            val packed = adpcm[6 + i].toInt() and 0xFF
            val nibL = packed and 0x0F
            val nibR = (packed ushr 4) and 0x0F

            val stepL = STEP_TABLE[idxL]
            var deltaL = stepL shr 3
            if ((nibL and 4) != 0) deltaL += stepL
            if ((nibL and 2) != 0) deltaL += stepL shr 1
            if ((nibL and 1) != 0) deltaL += stepL shr 2
            predL = (if ((nibL and 8) != 0) predL - deltaL else predL + deltaL).coerceIn(-32768, 32767)
            idxL = (idxL + INDEX_TABLE[nibL]).coerceIn(0, 88)
            out[outPos++] = (predL and 0xFF).toByte()
            out[outPos++] = ((predL ushr 8) and 0xFF).toByte()

            val stepR = STEP_TABLE[idxR]
            var deltaR = stepR shr 3
            if ((nibR and 4) != 0) deltaR += stepR
            if ((nibR and 2) != 0) deltaR += stepR shr 1
            if ((nibR and 1) != 0) deltaR += stepR shr 2
            predR = (if ((nibR and 8) != 0) predR - deltaR else predR + deltaR).coerceIn(-32768, 32767)
            idxR = (idxR + INDEX_TABLE[nibR]).coerceIn(0, 88)
            out[outPos++] = (predR and 0xFF).toByte()
            out[outPos++] = ((predR ushr 8) and 0xFF).toByte()
        }
        return out
    }
}

private class LeWriter {
    private val buf = ByteArrayOutputStream(64)
    fun u8(v: Int) = buf.write(v and 0xFF)
    fun bool(v: Boolean) = buf.write(if (v) 1 else 0)
    fun u16(v: Int) {
        buf.write(v and 0xFF)
        buf.write((v ushr 8) and 0xFF)
    }
    fun i16(v: Int) = u16(v)
    fun u32(v: Long) {
        buf.write((v and 0xFF).toInt())
        buf.write(((v ushr 8) and 0xFF).toInt())
        buf.write(((v ushr 16) and 0xFF).toInt())
        buf.write(((v ushr 24) and 0xFF).toInt())
    }
    fun u64(v: Long) {
        for (s in 0..56 step 8) {
            buf.write(((v ushr s) and 0xFFL).toInt())
        }
    }
    fun bytes(b: ByteArray) = buf.write(b)
    fun strU16(s: String) {
        val raw = s.toByteArray(Charsets.UTF_8)
        require(raw.size <= 65535)
        u16(raw.size)
        buf.write(raw)
    }
    fun toByteArray(): ByteArray = buf.toByteArray()
}

private class LeReader(data: ByteArray) {
    private val bb = ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN)
    fun u8(): Int = bb.get().toInt() and 0xFF
    fun bool(): Boolean = u8() != 0
    fun u16(): Int = bb.getShort().toInt() and 0xFFFF
    fun i16(): Short = bb.getShort()
    fun u32(): Long = bb.getInt().toLong() and 0xFFFFFFFFL
    fun u64(): Long = bb.getLong()
    fun bytes(len: Int): ByteArray {
        require(len in 0..MAX_MESSAGE_SIZE)
        val out = ByteArray(len)
        bb.get(out)
        return out
    }
    fun strU16(): String = bytes(u16()).toString(Charsets.UTF_8)
    fun optStrU16(): String? = if (u8() == 0) null else strU16()
}

object UdpWireCodec {
    fun normToU16(v: Float): Int = (v.coerceIn(0f, 1f) * 65535f).roundToInt()

    fun encodePacket(pkt: UdpPacket): ByteArray {
        val w = LeWriter()
        val verType = ((PROTOCOL_VERSION and 0x0F) shl 4) or (pkt.payload.typeId() and 0x0F)
        w.u8(verType)
        w.u8(pkt.flags)
        w.u32(pkt.sessionId)
        w.u32(pkt.seq)

        when (val p = pkt.payload) {
            is UdpPayload.AuthHello -> {
                w.u16(p.protoVer)
                w.bool(p.probeOnly)
                require(p.clientNonce.size == 8)
                w.bytes(p.clientNonce)
            }
            is UdpPayload.AuthResponse -> {
                w.u16(p.protoVer)
                when (val ak = p.authKind) {
                    AuthKind.Password -> w.u8(0)
                    is AuthKind.TrustedToken -> {
                        w.u8(1)
                        w.strU16(ak.clientId)
                    }
                }
                val c = p.initialConfig.sanitized()
                w.u8(c.jpegQuality)
                w.u8(c.targetFps)
                w.u8(c.scalePercent)
                w.bool(c.audioEnabled)
                require(p.response.size == 32)
                w.bytes(p.response)
                w.strU16(p.clientId)
                w.strU16(p.clientName)
            }
            is UdpPayload.MouseAbs -> {
                w.u16(p.nx)
                w.u16(p.ny)
            }
            is UdpPayload.MouseRel -> {
                val count = p.deltas.size.coerceAtMost(4)
                w.u8(count)
                for (i in 0 until count) {
                    val d = p.deltas[i]
                    w.u32(d.moveSeq)
                    w.i16(d.dx.toInt())
                    w.i16(d.dy.toInt())
                }
            }
            is UdpPayload.InputReliable -> when (val ev = p.event) {
                is InputEvent.MouseButton -> {
                    w.u8(0)
                    w.u8(ev.button.wireId)
                    w.bool(ev.pressed)
                }
                is InputEvent.MouseWheel -> {
                    w.u8(1)
                    val dxq = (ev.deltaX * 120f).roundToInt().coerceIn(-32767, 32767)
                    val dyq = (ev.deltaY * 120f).roundToInt().coerceIn(-32767, 32767)
                    w.i16(dxq)
                    w.i16(dyq)
                }
                is InputEvent.Key -> {
                    w.u8(2)
                    w.u16(ev.vk)
                    w.bool(ev.pressed)
                }
                InputEvent.ReleaseAllKeys -> w.u8(3)
                else -> error("InputReliable cannot encode $ev")
            }
            is UdpPayload.Ack -> {
                w.u8(p.channel)
                w.u32(p.ackSeq)
                w.u32(p.ackMask)
            }
            is UdpPayload.Control -> when (val cmd = p.cmd) {
                is ControlCmd.UpdateConfig -> {
                    val c = cmd.config.sanitized()
                    w.u8(0)
                    w.u8(c.jpegQuality)
                    w.u8(c.targetFps)
                    w.u8(c.scalePercent)
                    w.bool(c.audioEnabled)
                }
                is ControlCmd.SetPrivacyScreen -> {
                    w.u8(1)
                    w.bool(cmd.enabled)
                }
                ControlCmd.LockRemoteWorkstation -> w.u8(2)
                ControlCmd.Disconnect -> w.u8(3)
                is ControlCmd.PrivacyScreenState -> {
                    w.u8(4)
                    w.bool(cmd.enabled)
                }
                is ControlCmd.Notice -> {
                    w.u8(5)
                    w.strU16(cmd.text)
                }
                ControlCmd.RequestKeyframe -> w.u8(6)
                is ControlCmd.ClipboardChunk -> {
                    w.u8(7)
                    w.u32(cmd.transferId)
                    w.u16(cmd.chunkIdx)
                    w.u16(cmd.totalChunks)
                    w.u16(cmd.data.size)
                    w.bytes(cmd.data)
                }
            }
            is UdpPayload.VideoNack -> {
                w.u32(p.frameSeq)
                val count = p.missingShards.size.coerceAtMost(32)
                w.u8(count)
                for (i in 0 until count) {
                    w.u16(p.missingShards[i])
                }
            }
            is UdpPayload.Ping -> w.u64(p.timestampMs)
            is UdpPayload.Pong -> w.u64(p.timestampMs)
            is UdpPayload.Feedback -> {
                w.u16(p.rttMs)
                w.u16(p.lossPermille)
                w.u16(p.jitterMs)
                w.u16(p.recvKbps)
                w.u8(p.decodedFps)
                w.bool(p.needKeyframe)
            }
            else -> error("Client does not encode ${p.typeId()}")
        }
        return w.toByteArray()
    }

    fun decodePacket(bytes: ByteArray): UdpPacket {
        val r = LeReader(bytes)
        val verType = r.u8()
        val ver = (verType ushr 4) and 0x0F
        require(ver == PROTOCOL_VERSION) { "Unsupported UDP version: $ver" }
        val pktType = verType and 0x0F
        val flags = r.u8()
        val sessionId = r.u32()
        val seq = r.u32()

        val payload: UdpPayload = when (pktType) {
            0x0 -> UdpPayload.AuthHello(r.u16(), r.bool(), r.bytes(8))
            0x1 -> UdpPayload.AuthChallenge(
                protoVer = r.u16(),
                probeOnly = r.bool(),
                nonce = r.bytes(32),
                screenW = r.u32().toInt(),
                screenH = r.u32().toInt(),
                hostName = r.strU16(),
            )
            0x3 -> UdpPayload.AuthResult(
                ok = r.bool(),
                reason = r.optStrU16(),
                issuedTrustToken = r.optStrU16(),
            )
            0x4 -> UdpPayload.MouseAbs(r.u16(), r.u16())
            0x7 -> UdpPayload.Ack(r.u8(), r.u32(), r.u32())
            0x8 -> {
                val cmdTag = r.u8()
                val cmd = when (cmdTag) {
                    0 -> ControlCmd.UpdateConfig(
                        StreamConfig(r.u8(), r.u8(), r.u8(), r.bool()).sanitized()
                    )
                    1 -> ControlCmd.SetPrivacyScreen(r.bool())
                    2 -> ControlCmd.LockRemoteWorkstation
                    3 -> ControlCmd.Disconnect
                    4 -> ControlCmd.PrivacyScreenState(r.bool())
                    5 -> ControlCmd.Notice(r.strU16())
                    6 -> ControlCmd.RequestKeyframe
                    7 -> ControlCmd.ClipboardChunk(
                        transferId = r.u32(),
                        chunkIdx = r.u16(),
                        totalChunks = r.u16(),
                        data = r.bytes(r.u16()),
                    )
                    else -> error("Unknown control cmd $cmdTag")
                }
                UdpPayload.Control(cmd)
            }
            0x9 -> UdpPayload.Ping(r.u64())
            0xA -> UdpPayload.Pong(r.u64())
            0xB -> UdpPayload.Feedback(r.u16(), r.u16(), r.u16(), r.u16(), r.u8(), r.bool())
            0xC -> UdpPayload.AudioPacket(
                sampleRate = r.u32().toInt(),
                channels = r.u8(),
                codec = r.u8(),
                sampleFrames = r.u16(),
                payload = r.bytes(r.u16()),
            )
            0xD -> UdpPayload.VideoShard(
                shardIdx = r.u16(),
                dataShards = r.u16(),
                parityShards = r.u8(),
                fecGroupSize = r.u8(),
                data = r.bytes(r.u16()),
            )
            0xE -> {
                val frameSeq = r.u32()
                val count = r.u8().coerceAtMost(32)
                val missing = List(count) { r.u16() }
                UdpPayload.VideoNack(frameSeq, missing)
            }
            else -> error("Unsupported server UDP pktType $pktType")
        }
        return UdpPacket(flags, sessionId, seq, payload)
    }

    fun decodeVideoFramePayload(bytes: ByteArray): DecodedVideoPayload {
        val r = LeReader(bytes)
        val frameKind = r.u8()
        val effectiveQuality = r.u8()
        val capW = r.u16()
        val capH = r.u16()
        val encW = r.u16()
        val encH = r.u16()
        val rx = r.u16()
        val ry = r.u16()
        val rw = r.u16()
        val rh = r.u16()
        val len = r.u32().toInt()
        require(len in 1..MAX_MESSAGE_SIZE) { "Invalid video payload len: $len" }
        val data = r.bytes(len)
        return DecodedVideoPayload(
            frameKind, effectiveQuality, capW, capH, encW, encH, rx, ry, rw, rh, data
        )
    }

    fun writeFramedPacket(out: OutputStream, pkt: UdpPacket) {
        val wire = encodePacket(pkt)
        require(wire.size <= MAX_TCP_FRAME_BYTES) { "TCP frame too large: ${wire.size}" }
        val lenBytes = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(wire.size).array()
        out.write(lenBytes)
        out.write(wire)
        out.flush()
    }

    fun readFramedPacket(input: DataInputStream): UdpPacket {
        val lenBytes = ByteArray(4)
        input.readFully(lenBytes)
        val len = ByteBuffer.wrap(lenBytes).order(ByteOrder.LITTLE_ENDIAN).int
        require(len in 1..MAX_TCP_FRAME_BYTES) { "Invalid TCP frame length: $len" }
        val buf = ByteArray(len)
        input.readFully(buf)
        return decodePacket(buf)
    }
}

object ClipboardCodec {
    fun sha256Hex(text: String): String {
        val md = MessageDigest.getInstance("SHA-256")
        val bytes = md.digest(text.toByteArray(Charsets.UTF_8))
        return bytes.joinToString("") { "%02x".format(it) }
    }

    fun splitChunks(text: String): List<Triple<Int, Int, ByteArray>> {
        val raw = text.toByteArray(Charsets.UTF_8)
        val clamped = if (raw.size <= MAX_CLIPBOARD_BYTES) raw else raw.copyOf(MAX_CLIPBOARD_BYTES)
        if (clamped.isEmpty()) return listOf(Triple(0, 1, ByteArray(0)))
        val parts = mutableListOf<ByteArray>()
        var off = 0
        while (off < clamped.size) {
            val end = (off + CLIPBOARD_CHUNK_BYTES).coerceAtMost(clamped.size)
            parts.add(clamped.copyOfRange(off, end))
            off = end
        }
        val total = parts.size
        return parts.mapIndexed { idx, bytes -> Triple(idx, total, bytes) }
    }
}

class ClipboardReassembler {
    private var activeId: Long = -1L
    private var total = 0
    private val chunks = sortedMapOf<Int, ByteArray>()

    @Synchronized
    fun pushChunk(transferId: Long, chunkIdx: Int, totalChunks: Int, data: ByteArray): String? {
        if (totalChunks <= 0 || chunkIdx !in 0 until totalChunks) return null
        if (activeId != transferId || total != totalChunks) {
            activeId = transferId
            total = totalChunks
            chunks.clear()
        }
        chunks[chunkIdx] = data
        if (chunks.size == total) {
            val out = ByteArrayOutputStream()
            for (i in 0 until total) {
                chunks[i]?.let { out.write(it) }
            }
            activeId = -1L
            total = 0
            chunks.clear()
            return out.toByteArray().toString(Charsets.UTF_8)
        }
        return null
    }
}

class FecFrameReassembler {
    private class Slot(
        val dataShards: Int,
        val fecGroupSize: Int,
        val parityShards: Int,
        val firstSeenMs: Long = System.currentTimeMillis(),
    ) {
        val received = arrayOfNulls<ByteArray>(dataShards)
        val parity = arrayOfNulls<ByteArray>(parityShards)
        var receivedCount = 0
        var lastNackMs = 0L
        var nackCount = 0
        var completed = false
    }

    private val slots = sortedMapOf<Long, Slot>()
    private var lastCompletedSeq = 0L
    var completedFrames = 0L
        private set
    var abandonedFrames = 0L
        private set
    var fecRecoveredShards = 0L
        private set

    data class PushResult(val completed: Pair<Long, ByteArray>?, val hadGap: Boolean)

    @Synchronized
    fun pendingNacks(nowMs: Long = System.currentTimeMillis()): List<Pair<Long, List<Int>>> {
        val newest = maxOf(slots.keys.maxOrNull() ?: 0L, lastCompletedSeq)
        val out = mutableListOf<Pair<Long, List<Int>>>()
        for ((seq, slot) in slots) {
            if (slot.completed || slot.receivedCount >= slot.dataShards || slot.nackCount >= 2) continue
            val age = nowMs - slot.firstSeenMs
            val firstDue = slot.nackCount == 0 && (age >= 12L || seq < newest)
            val retryDue = slot.nackCount == 1 && (nowMs - slot.lastNackMs) >= 20L
            if (firstDue || retryDue) {
                val miss = mutableListOf<Int>()
                for (i in 0 until slot.dataShards) {
                    if (slot.received[i] == null) {
                        miss.add(i)
                        if (miss.size >= 32) break
                    }
                }
                if (miss.isNotEmpty()) {
                    slot.nackCount++
                    slot.lastNackMs = nowMs
                    out.add(seq to miss)
                }
            }
        }
        return out
    }

    @Synchronized
    fun pushShard(frameSeq: Long, shard: UdpPayload.VideoShard): PushResult {
        if ((frameSeq <= lastCompletedSeq && !slots.containsKey(frameSeq)) || shard.dataShards <= 0) {
            return PushResult(null, false)
        }
        val now = System.currentTimeMillis()
        val slot = slots.getOrPut(frameSeq) {
            Slot(shard.dataShards, shard.fecGroupSize, shard.parityShards, now)
        }
        if (slot.completed || slot.dataShards != shard.dataShards) {
            return PushResult(null, false)
        }
        if (shard.shardIdx < shard.dataShards) {
            if (slot.received[shard.shardIdx] == null) {
                slot.received[shard.shardIdx] = shard.data
                slot.receivedCount++
            }
        } else {
            val pidx = shard.shardIdx - shard.dataShards
            if (pidx in slot.parity.indices && slot.parity[pidx] == null) {
                slot.parity[pidx] = shard.data
            }
        }

        if (slot.receivedCount < slot.dataShards && slot.fecGroupSize >= 2) {
            val gsz = slot.fecGroupSize
            for (g in slot.parity.indices) {
                val pBuf = slot.parity[g] ?: continue
                val start = g * gsz
                val end = (start + gsz).coerceAtMost(slot.dataShards)
                var missingIdx = -1
                var missingCount = 0
                for (idx in start until end) {
                    if (slot.received[idx] == null) {
                        missingIdx = idx
                        missingCount++
                        if (missingCount > 1) break
                    }
                }
                if (missingCount == 1 && missingIdx >= 0) {
                    val rec = pBuf.copyOf()
                    for (idx in start until end) {
                        if (idx == missingIdx) continue
                        val other = slot.received[idx] ?: continue
                        val lim = rec.size.coerceAtMost(other.size)
                        for (i in 0 until lim) {
                            rec[i] = (rec[i].toInt() xor other[i].toInt()).toByte()
                        }
                    }
                    slot.received[missingIdx] = rec
                    slot.receivedCount++
                    fecRecoveredShards++
                }
            }
        }

        if (slot.receivedCount == slot.dataShards) {
            slot.completed = true
            val out = ByteArrayOutputStream(slot.dataShards * 1024)
            for (c in slot.received) {
                if (c != null) out.write(c)
            }
            var hadGap = lastCompletedSeq > 0 && frameSeq > lastCompletedSeq + 1
            slots.remove(frameSeq)
            val expiredOlder = slots.entries.filter { it.key < frameSeq && now - it.value.firstSeenMs >= 60L }.map { it.key }
            for (k in expiredOlder) {
                val removed = slots.remove(k)
                if (removed != null && !removed.completed) {
                    abandonedFrames++
                    hadGap = true
                }
            }
            if (slots.keys.any { it < frameSeq }) {
                hadGap = false
            }
            if (frameSeq > lastCompletedSeq) lastCompletedSeq = frameSeq
            completedFrames++
            return PushResult(frameSeq to out.toByteArray(), hadGap)
        }

        val stale = slots.entries.filter { it.key != frameSeq && now - it.value.firstSeenMs > 400L }.map { it.key }
        var hadStale = false
        for (k in stale) {
            slots.remove(k)
            abandonedFrames++
            hadStale = true
        }
        return PushResult(null, hadStale)
    }
}
