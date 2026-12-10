package com.gansxx.remotewindow.protocol

import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

const val PROTOCOL_VERSION: Int = 3
const val DEFAULT_PORT: Int = 33990
const val MAX_MESSAGE_SIZE: Int = 16 * 1024 * 1024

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
    Middle(2),
}

sealed interface InputEvent {
    data class MouseMove(val x: Float, val y: Float) : InputEvent
    data class MouseButton(val button: MouseBtn, val pressed: Boolean) : InputEvent
    data class MouseWheel(val deltaX: Float, val deltaY: Float) : InputEvent
    data class Key(val vk: Int, val pressed: Boolean) : InputEvent
    data object ReleaseAllKeys : InputEvent
}

sealed interface AuthKind {
    data object Password : AuthKind
    data class TrustedToken(val clientId: String) : AuthKind
}

sealed interface ClientMessage {
    data class AuthResponse(
        val protocolVersion: Int,
        val authKind: AuthKind,
        val clientId: String,
        val clientName: String,
        val response: ByteArray,
        val initialConfig: StreamConfig,
    ) : ClientMessage

    data class UpdateConfig(val config: StreamConfig) : ClientMessage
    data class Input(val event: InputEvent) : ClientMessage
    data class Ping(val seq: Long, val timestampMs: Long) : ClientMessage
    data object Disconnect : ClientMessage
    data class SetPrivacyScreen(val enabled: Boolean) : ClientMessage
    data object LockRemoteWorkstation : ClientMessage
}

sealed interface ServerMessage {
    data class AuthChallenge(
        val protocolVersion: Int,
        val nonce: ByteArray,
        val hostName: String,
        val screenWidth: Int,
        val screenHeight: Int,
    ) : ServerMessage

    data class AuthResult(
        val ok: Boolean,
        val reason: String?,
        val issuedTrustToken: String?,
    ) : ServerMessage

    data class VideoFrame(
        val seq: Long,
        val captureWidth: Int,
        val captureHeight: Int,
        val encodedWidth: Int,
        val encodedHeight: Int,
        val jpegData: ByteArray,
    ) : ServerMessage

    data class AudioFrame(
        val seq: Long,
        val sampleRate: Int,
        val channels: Int,
        val pcmI16Le: ByteArray,
    ) : ServerMessage

    data class Pong(val seq: Long, val timestampMs: Long) : ServerMessage
    data class Notice(val text: String) : ServerMessage
    data class PrivacyScreenState(val enabled: Boolean) : ServerMessage
}

object HmacAuth {
    fun computeResponse(secret: String, nonce: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(secret.toByteArray(Charsets.UTF_8), "HmacSHA256"))
        return mac.doFinal(nonce)
    }
}

private class BincodeWriter {
    private val buf = ByteArrayOutputStream(128)

    fun u8(v: Int) {
        buf.write(v and 0xFF)
    }

    fun bool(v: Boolean) {
        buf.write(if (v) 1 else 0)
    }

    fun u16(v: Int) {
        buf.write(v and 0xFF)
        buf.write((v ushr 8) and 0xFF)
    }

    fun u32(v: Int) {
        buf.write(v and 0xFF)
        buf.write((v ushr 8) and 0xFF)
        buf.write((v ushr 16) and 0xFF)
        buf.write((v ushr 24) and 0xFF)
    }

    fun u64(v: Long) {
        for (shift in 0..56 step 8) {
            buf.write(((v ushr shift) and 0xFFL).toInt())
        }
    }

    fun f32(v: Float) {
        u32(java.lang.Float.floatToRawIntBits(v))
    }

    fun fixedBytes(bytes: ByteArray, expectedLen: Int) {
        require(bytes.size == expectedLen) { "Expected $expectedLen bytes, got ${bytes.size}" }
        buf.write(bytes)
    }

    fun string(s: String) {
        val raw = s.toByteArray(Charsets.UTF_8)
        u64(raw.size.toLong())
        buf.write(raw)
    }

    fun toByteArray(): ByteArray = buf.toByteArray()
}

private class BincodeReader(data: ByteArray) {
    private val bb = ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN)

    fun u8(): Int = bb.get().toInt() and 0xFF
    fun bool(): Boolean = u8() != 0
    fun u16(): Int = bb.getShort().toInt() and 0xFFFF
    fun u32(): Int = bb.getInt()
    fun u64(): Long = bb.getLong()

    fun fixedBytes(len: Int): ByteArray {
        val out = ByteArray(len)
        bb.get(out)
        return out
    }

    fun byteVec(): ByteArray {
        val lenLong = u64()
        require(lenLong in 0..MAX_MESSAGE_SIZE.toLong()) { "Invalid vec length: $lenLong" }
        val out = ByteArray(lenLong.toInt())
        bb.get(out)
        return out
    }

    fun string(): String = byteVec().toString(Charsets.UTF_8)

    fun optString(): String? = if (u8() == 0) null else string()
}

object WireCodec {
    fun encodeClientMessage(msg: ClientMessage): ByteArray {
        val w = BincodeWriter()
        when (msg) {
            is ClientMessage.AuthResponse -> {
                w.u32(0)
                w.u16(msg.protocolVersion)
                when (val ak = msg.authKind) {
                    AuthKind.Password -> w.u32(0)
                    is AuthKind.TrustedToken -> {
                        w.u32(1)
                        w.string(ak.clientId)
                    }
                }
                w.string(msg.clientId)
                w.string(msg.clientName)
                w.fixedBytes(msg.response, 32)
                writeStreamConfig(w, msg.initialConfig)
            }
            is ClientMessage.UpdateConfig -> {
                w.u32(1)
                writeStreamConfig(w, msg.config)
            }
            is ClientMessage.Input -> {
                w.u32(2)
                when (val ev = msg.event) {
                    is InputEvent.MouseMove -> {
                        w.u32(0)
                        w.f32(ev.x)
                        w.f32(ev.y)
                    }
                    is InputEvent.MouseButton -> {
                        w.u32(1)
                        w.u32(ev.button.wireId)
                        w.bool(ev.pressed)
                    }
                    is InputEvent.MouseWheel -> {
                        w.u32(2)
                        w.f32(ev.deltaX)
                        w.f32(ev.deltaY)
                    }
                    is InputEvent.Key -> {
                        w.u32(3)
                        w.u16(ev.vk)
                        w.bool(ev.pressed)
                    }
                    InputEvent.ReleaseAllKeys -> w.u32(4)
                }
            }
            is ClientMessage.Ping -> {
                w.u32(3)
                w.u64(msg.seq)
                w.u64(msg.timestampMs)
            }
            ClientMessage.Disconnect -> w.u32(4)
            is ClientMessage.SetPrivacyScreen -> {
                w.u32(5)
                w.bool(msg.enabled)
            }
            ClientMessage.LockRemoteWorkstation -> w.u32(6)
        }
        return w.toByteArray()
    }

    private fun writeStreamConfig(w: BincodeWriter, cfg: StreamConfig) {
        val c = cfg.sanitized()
        w.u8(c.jpegQuality)
        w.u8(c.targetFps)
        w.u8(c.scalePercent)
        w.bool(c.audioEnabled)
    }

    fun decodeServerMessage(payload: ByteArray): ServerMessage {
        val r = BincodeReader(payload)
        return when (val variant = r.u32()) {
            0 -> ServerMessage.AuthChallenge(
                protocolVersion = r.u16(),
                nonce = r.fixedBytes(32),
                hostName = r.string(),
                screenWidth = r.u32(),
                screenHeight = r.u32(),
            )
            1 -> ServerMessage.AuthResult(
                ok = r.bool(),
                reason = r.optString(),
                issuedTrustToken = r.optString(),
            )
            2 -> ServerMessage.VideoFrame(
                seq = r.u64(),
                captureWidth = r.u32(),
                captureHeight = r.u32(),
                encodedWidth = r.u32(),
                encodedHeight = r.u32(),
                jpegData = r.byteVec(),
            )
            3 -> ServerMessage.AudioFrame(
                seq = r.u64(),
                sampleRate = r.u32(),
                channels = r.u16(),
                pcmI16Le = r.byteVec(),
            )
            4 -> ServerMessage.Pong(
                seq = r.u64(),
                timestampMs = r.u64(),
            )
            5 -> ServerMessage.Notice(r.string())
            6 -> ServerMessage.PrivacyScreenState(r.bool())
            else -> error("Unknown ServerMessage variant: $variant")
        }
    }

    fun writeFramed(out: DataOutputStream, msg: ClientMessage): Int {
        val payload = encodeClientMessage(msg)
        require(payload.isNotEmpty() && payload.size <= MAX_MESSAGE_SIZE)
        out.writeInt(payload.size) // big-endian 4-byte length prefix
        out.write(payload)
        out.flush()
        return 4 + payload.size
    }

    fun readFramed(input: DataInputStream): Pair<ServerMessage, Int> {
        val len = input.readInt()
        if (len <= 0 || len > MAX_MESSAGE_SIZE) {
            throw EOFException("Invalid incoming frame length: $len")
        }
        val payload = ByteArray(len)
        input.readFully(payload)
        return decodeServerMessage(payload) to (4 + len)
    }
}
