package com.gansxx.remotewindow.net

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Build
import com.gansxx.remotewindow.audio.AndroidAudioPlayer
import com.gansxx.remotewindow.data.SessionLogEntry
import com.gansxx.remotewindow.protocol.AuthKind
import com.gansxx.remotewindow.protocol.ClientMessage
import com.gansxx.remotewindow.protocol.DEFAULT_PORT
import com.gansxx.remotewindow.protocol.HmacAuth
import com.gansxx.remotewindow.protocol.InputEvent
import com.gansxx.remotewindow.protocol.PROTOCOL_VERSION
import com.gansxx.remotewindow.protocol.ServerMessage
import com.gansxx.remotewindow.protocol.StreamConfig
import com.gansxx.remotewindow.protocol.WireCodec
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

enum class ConnectionPhase {
    Connecting,
    Connected,
    Disconnected,
}

data class SessionUiState(
    val phase: ConnectionPhase = ConnectionPhase.Connecting,
    val error: String? = null,
    val hostName: String = "",
    val captureWidth: Int = 0,
    val captureHeight: Int = 0,
    val linkMode: String = "链路探测中",
    val localAddr: String = "",
    val peerAddr: String = "",
    val fps: Float = 0f,
    val rttMs: Long? = null,
    val lossPct: Float = 0f,
    val rxKbps: Float = 0f,
    val txKbps: Float = 0f,
    val audioKbps: Float = 0f,
    val totalRxBytes: Long = 0L,
    val totalTxBytes: Long = 0L,
    val privacyScreenActive: Boolean = false,
    val noticeText: String? = null,
    val issuedTrustToken: String? = null,
    val usedPasswordlessToken: Boolean = false,
    val frameSeq: Long = 0L,
    val frameBitmap: Bitmap? = null,
)

class RemoteClientSession(
    private val rawAddr: String,
    private val password: String,
    private val trustToken: String?,
    private val clientId: String,
    initialConfig: StreamConfig,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _state = MutableStateFlow(SessionUiState())
    val state: StateFlow<SessionUiState> = _state.asStateFlow()

    private val stopFlag = AtomicBoolean(false)
    private val txQueue = ArrayBlockingQueue<ClientMessage>(128)
    private val pendingVideo = AtomicReference<ServerMessage.VideoFrame?>(null)
    private val audioPlayer = AndroidAudioPlayer(!initialConfig.audioEnabled)

    private val totalRxBytes = AtomicLong(0L)
    private val totalTxBytes = AtomicLong(0L)
    private var totalDecodedFrames = 0L
    private var totalDroppedFrames = 0L
    private var rttSumMs = 0L
    private var rttSamples = 0L
    private var startTimeMs = System.currentTimeMillis()
    private var socketRef: Socket? = null
    private var job: Job? = null

    fun start(config: StreamConfig) {
        startTimeMs = System.currentTimeMillis()
        job = scope.launch {
            try {
                runSession(config.sanitized())
            } catch (t: Throwable) {
                if (!stopFlag.get()) {
                    _state.value = _state.value.copy(
                        phase = ConnectionPhase.Disconnected,
                        error = t.message ?: "连接失败",
                    )
                }
            } finally {
                audioPlayer.release()
                runCatching { socketRef?.close() }
            }
        }
    }

    fun sendInput(event: InputEvent) {
        txQueue.offer(ClientMessage.Input(event))
    }

    fun updateConfig(config: StreamConfig) {
        val c = config.sanitized()
        audioPlayer.setMuted(!c.audioEnabled)
        txQueue.offer(ClientMessage.UpdateConfig(c))
    }

    fun setPrivacyScreen(enabled: Boolean) {
        txQueue.offer(ClientMessage.SetPrivacyScreen(enabled))
    }

    fun lockRemoteWorkstation() {
        txQueue.offer(ClientMessage.LockRemoteWorkstation)
    }

    fun disconnect() {
        if (stopFlag.getAndSet(true)) return
        txQueue.offer(ClientMessage.Disconnect)
        runCatching { socketRef?.close() }
        audioPlayer.release()
        _state.value = _state.value.copy(phase = ConnectionPhase.Disconnected)
        scope.cancel()
    }

    fun buildLogEntry(): SessionLogEntry {
        val st = _state.value
        val dur = ((System.currentTimeMillis() - startTimeMs).coerceAtLeast(100L) / 1000f)
        val totalExpected = totalDecodedFrames + totalDroppedFrames
        val avgLoss = if (totalExpected > 0) (totalDroppedFrames * 100f / totalExpected) else 0f
        return SessionLogEntry(
            hostName = st.hostName.ifBlank { rawAddr },
            peerAddr = st.peerAddr.ifBlank { rawAddr },
            linkMode = st.linkMode,
            durationSecs = dur,
            avgFps = totalDecodedFrames / dur,
            avgLossPct = avgLoss.coerceIn(0f, 100f),
            avgRxKbps = (st.totalRxBytes / 1024f) / dur,
            avgTxKbps = (st.totalTxBytes / 1024f) / dur,
            totalRxBytes = st.totalRxBytes,
            totalTxBytes = st.totalTxBytes,
            avgRttMs = if (rttSamples > 0) (rttSumMs.toFloat() / rttSamples) else null,
        )
    }

    private suspend fun runSession(initialConfig: StreamConfig) {
        val (host, port) = parseHostPort(rawAddr)
        val attemptResult = if (!trustToken.isNullOrBlank() && clientId.isNotBlank()) {
            try {
                handshake(host, port, trustToken, AuthKind.TrustedToken(clientId), initialConfig, true)
            } catch (e: Throwable) {
                if (password.isNotBlank()) {
                    handshake(host, port, password, AuthKind.Password, initialConfig, false)
                } else {
                    throw e
                }
            }
        } else {
            handshake(host, port, password, AuthKind.Password, initialConfig, false)
        }

        val (socket, input, output, issuedToken, usedToken) = attemptResult
        socketRef = socket

        val localDesc = "${socket.localAddress.hostAddress}:${socket.localPort}"
        val peerDesc = "${socket.inetAddress.hostAddress}:${socket.port}"
        val linkMode = classifyLink(socket.inetAddress)

        _state.value = _state.value.copy(
            phase = ConnectionPhase.Connected,
            linkMode = linkMode,
            localAddr = localDesc,
            peerAddr = peerDesc,
            issuedTrustToken = issuedToken,
            usedPasswordlessToken = usedToken,
            totalRxBytes = totalRxBytes.get(),
            totalTxBytes = totalTxBytes.get(),
        )

        val pendingPings = ConcurrentHashMap<Long, Long>()

        // 1-slot JPEG decoder loop on Default dispatcher
        val decodeJob = scope.launch(Dispatchers.Default) {
            var winStart = System.currentTimeMillis()
            var framesInWin = 0
            var prevMaxSeq = 0L
            var winMaxSeq = 0L
            var prevRx = totalRxBytes.get()
            var prevTx = totalTxBytes.get()

            while (isActive && !stopFlag.get()) {
                val frame = pendingVideo.getAndSet(null)
                if (frame == null) {
                    delay(8)
                    continue
                }
                val bmp = BitmapFactory.decodeByteArray(frame.jpegData, 0, frame.jpegData.size)
                if (bmp != null) {
                    framesInWin++
                    totalDecodedFrames++
                    if (frame.seq > winMaxSeq) winMaxSeq = frame.seq
                    val now = System.currentTimeMillis()
                    val elapsedMs = now - winStart
                    var cur = _state.value.copy(
                        captureWidth = frame.captureWidth,
                        captureHeight = frame.captureHeight,
                        frameSeq = frame.seq,
                        frameBitmap = bmp,
                        totalRxBytes = totalRxBytes.get(),
                        totalTxBytes = totalTxBytes.get(),
                    )
                    if (elapsedMs >= 1000L) {
                        val secs = elapsedMs / 1000f
                        val rxNow = totalRxBytes.get()
                        val txNow = totalTxBytes.get()
                        val expectedDelta = (winMaxSeq - prevMaxSeq).coerceAtLeast(0L)
                        val dropped = (expectedDelta - framesInWin).coerceAtLeast(0L)
                        totalDroppedFrames += dropped
                        val lossPct = if (expectedDelta > 0) (dropped * 100f / expectedDelta).coerceIn(0f, 100f) else 0f
                        cur = cur.copy(
                            fps = framesInWin / secs,
                            lossPct = lossPct,
                            rxKbps = ((rxNow - prevRx) / 1024f) / secs,
                            txKbps = ((txNow - prevTx) / 1024f) / secs,
                        )
                        prevRx = rxNow
                        prevTx = txNow
                        prevMaxSeq = winMaxSeq
                        framesInWin = 0
                        winStart = now
                    }
                    _state.value = cur
                }
            }
        }

        // Writer loop + 2s Ping
        val writeJob = scope.launch(Dispatchers.IO) {
            var pingSeq = 0L
            var lastPingAt = 0L
            while (isActive && !stopFlag.get()) {
                val now = System.currentTimeMillis()
                if (now - lastPingAt >= 2000L) {
                    pingSeq++
                    lastPingAt = now
                    pendingPings[pingSeq] = now
                    val written = WireCodec.writeFramed(output, ClientMessage.Ping(pingSeq, now))
                    totalTxBytes.addAndGet(written.toLong())
                }
                val next = txQueue.poll()
                if (next != null) {
                    val written = WireCodec.writeFramed(output, next)
                    totalTxBytes.addAndGet(written.toLong())
                    if (next is ClientMessage.Disconnect) break
                } else {
                    delay(8)
                }
            }
        }

        var audioWinStart = System.currentTimeMillis()
        var audioWinBytes = 0L

        while (!stopFlag.get()) {
            val (msg, wireBytes) = WireCodec.readFramed(input)
            val rxTotal = totalRxBytes.addAndGet(wireBytes.toLong())
            when (msg) {
                is ServerMessage.VideoFrame -> pendingVideo.set(msg)
                is ServerMessage.AudioFrame -> {
                    audioPlayer.writePcm(msg.sampleRate, msg.channels, msg.pcmI16Le)
                    audioWinBytes += msg.pcmI16Le.size
                    val now = System.currentTimeMillis()
                    if (now - audioWinStart >= 1000L) {
                        val kbps = (audioWinBytes / 1024f) / ((now - audioWinStart) / 1000f)
                        _state.value = _state.value.copy(audioKbps = kbps, totalRxBytes = rxTotal)
                        audioWinBytes = 0L
                        audioWinStart = now
                    }
                }
                is ServerMessage.Pong -> {
                    pendingPings.remove(msg.seq)
                    val rtt = (System.currentTimeMillis() - msg.timestampMs).coerceAtLeast(0L)
                    rttSumMs += rtt
                    rttSamples++
                    _state.value = _state.value.copy(rttMs = rtt, totalRxBytes = rxTotal)
                }
                is ServerMessage.PrivacyScreenState -> {
                    _state.value = _state.value.copy(
                        privacyScreenActive = msg.enabled,
                        totalRxBytes = rxTotal,
                    )
                }
                is ServerMessage.Notice -> {
                    _state.value = _state.value.copy(noticeText = msg.text, totalRxBytes = rxTotal)
                }
                else -> {}
            }
        }

        decodeJob.cancel()
        writeJob.cancel()
    }

    private data class HandshakeOk(
        val socket: Socket,
        val input: DataInputStream,
        val output: DataOutputStream,
        val issuedTrustToken: String?,
        val usedToken: Boolean,
    )

    private fun handshake(
        host: String,
        port: Int,
        secret: String,
        authKind: AuthKind,
        initialConfig: StreamConfig,
        usedToken: Boolean,
    ): HandshakeOk {
        val socket = Socket()
        socket.tcpNoDelay = true
        socket.connect(InetSocketAddress(host, port), 8000)
        socket.soTimeout = 10000
        val input = DataInputStream(BufferedInputStream(socket.getInputStream()))
        val output = DataOutputStream(BufferedOutputStream(socket.getOutputStream()))

        val (first, rx0) = WireCodec.readFramed(input)
        totalRxBytes.addAndGet(rx0.toLong())

        when (first) {
            is ServerMessage.AuthChallenge -> {
                if (first.protocolVersion != PROTOCOL_VERSION) {
                    socket.close()
                    error("协议版本不兼容 (对端 v${first.protocolVersion}, Android v$PROTOCOL_VERSION)")
                }
                _state.value = _state.value.copy(
                    hostName = first.hostName,
                    captureWidth = first.screenWidth,
                    captureHeight = first.screenHeight,
                )
                val hmac = HmacAuth.computeResponse(secret, first.nonce)
                val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
                val tx0 = WireCodec.writeFramed(
                    output,
                    ClientMessage.AuthResponse(
                        protocolVersion = PROTOCOL_VERSION,
                        authKind = authKind,
                        clientId = clientId,
                        clientName = deviceName,
                        response = hmac,
                        initialConfig = initialConfig,
                    ),
                )
                totalTxBytes.addAndGet(tx0.toLong())

                val (res, rx1) = WireCodec.readFramed(input)
                totalRxBytes.addAndGet(rx1.toLong())
                when (res) {
                    is ServerMessage.AuthResult -> {
                        if (!res.ok) {
                            socket.close()
                            error(res.reason ?: "鉴权失败")
                        }
                        socket.soTimeout = 0
                        return HandshakeOk(socket, input, output, res.issuedTrustToken, usedToken)
                    }
                    else -> {
                        socket.close()
                        error("意外的鉴权响应")
                    }
                }
            }
            is ServerMessage.AuthResult -> {
                socket.close()
                error(first.reason ?: "连接被拒绝")
            }
            else -> {
                socket.close()
                error("无效握手消息")
            }
        }
    }

    private fun parseHostPort(raw: String): Pair<String, Int> {
        val t = raw.trim()
        val idx = t.lastIndexOf(':')
        return if (idx > 0 && idx < t.length - 1) {
            t.substring(0, idx) to (t.substring(idx + 1).toIntOrNull() ?: DEFAULT_PORT)
        } else {
            t to DEFAULT_PORT
        }
    }

    private fun classifyLink(addr: InetAddress): String {
        if (addr.isLoopbackAddress) return "本机回环 (Loopback)"
        val bytes = addr.address
        if (bytes.size == 4) {
            val a = bytes[0].toInt() and 0xFF
            val b = bytes[1].toInt() and 0xFF
            if (a == 100 && b in 64..127) return "Tailscale / 虚拟专网"
            if (a == 10 || (a == 192 && b == 168) || (a == 172 && b in 16..31)) {
                return "局域网直连 (LAN Direct TCP)"
            }
        }
        return "公网直连 (Direct TCP)"
    }
}
