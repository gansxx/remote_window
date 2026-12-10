package com.gansxx.remotewindow.net

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.os.Build
import com.gansxx.remotewindow.audio.AndroidAudioPlayer
import com.gansxx.remotewindow.data.SessionLogEntry
import com.gansxx.remotewindow.protocol.ACK_CHANNEL_CONTROL
import com.gansxx.remotewindow.protocol.ACK_CHANNEL_INPUT
import com.gansxx.remotewindow.protocol.AUDIO_CODEC_ADPCM
import com.gansxx.remotewindow.protocol.AuthKind
import com.gansxx.remotewindow.protocol.ControlCmd
import com.gansxx.remotewindow.protocol.DEFAULT_PORT
import com.gansxx.remotewindow.protocol.DecodedVideoPayload
import com.gansxx.remotewindow.protocol.FRAME_KIND_KEYFRAME
import com.gansxx.remotewindow.protocol.FecFrameReassembler
import com.gansxx.remotewindow.protocol.HmacAuth
import com.gansxx.remotewindow.protocol.ImaAdpcmDecoder
import com.gansxx.remotewindow.protocol.InputEvent
import com.gansxx.remotewindow.protocol.MouseRelEntry
import com.gansxx.remotewindow.protocol.PROTOCOL_VERSION
import com.gansxx.remotewindow.protocol.StreamConfig
import com.gansxx.remotewindow.protocol.UdpPacket
import com.gansxx.remotewindow.protocol.UdpPayload
import com.gansxx.remotewindow.protocol.UdpWireCodec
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
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.SocketTimeoutException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.abs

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
    val linkMode: String = "UDP v4 探测中",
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
    private val pendingVideo = AtomicReference<Pair<Long, DecodedVideoPayload>?>(null)
    private val audioPlayer = AndroidAudioPlayer(!initialConfig.audioEnabled)

    private val totalRxBytes = AtomicLong(0L)
    private val totalTxBytes = AtomicLong(0L)
    private val latestRttMs = AtomicLong(0L)
    private val latestJitterMs = AtomicLong(0L)
    private val latestLossPermille = AtomicInteger(0)
    private val latestDecFps = AtomicInteger(0)
    private val needKeyframe = AtomicBoolean(false)

    private var totalDecodedFrames = 0L
    private var totalDroppedFrames = 0L
    private var rttSumMs = 0L
    private var rttSamples = 0L
    private var startTimeMs = System.currentTimeMillis()
    private var socketRef: DatagramSocket? = null
    private var sessionId: Long = 0L
    private var job: Job? = null

    private val absSeq = AtomicLong(0L)
    private val relSeq = AtomicLong(0L)
    private val relHistory = ArrayDeque<MouseRelEntry>(4)
    private val reliableInSeq = AtomicLong(0L)
    private val reliableCtrlSeq = AtomicLong(0L)

    private data class RetryItem(val wire: ByteArray, var lastSentMs: Long, var retries: Int = 0)
    private val pendingReliableInput = ConcurrentHashMap<Long, RetryItem>()
    private val pendingReliableCtrl = ConcurrentHashMap<Long, RetryItem>()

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
        val sock = socketRef ?: return
        val sid = sessionId
        when (event) {
            is InputEvent.MouseMove -> {
                val seq = absSeq.incrementAndGet()
                val pkt = UdpPacket(
                    sessionId = sid,
                    seq = seq,
                    payload = UdpPayload.MouseAbs(
                        nx = UdpWireCodec.normToU16(event.x),
                        ny = UdpWireCodec.normToU16(event.y),
                    ),
                )
                sendAsync(sock, UdpWireCodec.encodePacket(pkt))
            }
            is InputEvent.MouseMoveRel -> {
                if (event.dx == 0 && event.dy == 0) return
                val seq = relSeq.incrementAndGet()
                val deltas: List<MouseRelEntry>
                synchronized(relHistory) {
                    relHistory.addLast(
                        MouseRelEntry(
                            seq,
                            event.dx.coerceIn(-32767, 32767).toShort(),
                            event.dy.coerceIn(-32767, 32767).toShort(),
                        )
                    )
                    while (relHistory.size > 4) relHistory.removeFirst()
                    deltas = relHistory.toList()
                }
                val pkt = UdpPacket(sessionId = sid, seq = seq, payload = UdpPayload.MouseRel(deltas))
                sendAsync(sock, UdpWireCodec.encodePacket(pkt))
            }
            else -> {
                val seq = reliableInSeq.incrementAndGet()
                val wire = UdpWireCodec.encodePacket(
                    UdpPacket(sessionId = sid, seq = seq, payload = UdpPayload.InputReliable(event))
                )
                pendingReliableInput[seq] = RetryItem(wire, System.currentTimeMillis())
                sendAsync(sock, wire)
            }
        }
    }

    fun updateConfig(config: StreamConfig) {
        val c = config.sanitized()
        audioPlayer.setMuted(!c.audioEnabled)
        sendReliableControl(ControlCmd.UpdateConfig(c))
    }

    fun setPrivacyScreen(enabled: Boolean) {
        sendReliableControl(ControlCmd.SetPrivacyScreen(enabled))
    }

    fun lockRemoteWorkstation() {
        sendReliableControl(ControlCmd.LockRemoteWorkstation)
    }

    fun disconnect() {
        if (stopFlag.getAndSet(true)) return
        socketRef?.let { sock ->
            runCatching {
                val seq = reliableCtrlSeq.incrementAndGet()
                val wire = UdpWireCodec.encodePacket(
                    UdpPacket(sessionId = sessionId, seq = seq, payload = UdpPayload.Control(ControlCmd.Disconnect))
                )
                sock.send(DatagramPacket(wire, wire.size))
            }
        }
        runCatching { socketRef?.close() }
        audioPlayer.release()
        _state.value = _state.value.copy(phase = ConnectionPhase.Disconnected)
        scope.cancel()
    }

    private fun sendReliableControl(cmd: ControlCmd) {
        val sock = socketRef ?: return
        val seq = reliableCtrlSeq.incrementAndGet()
        val wire = UdpWireCodec.encodePacket(
            UdpPacket(sessionId = sessionId, seq = seq, payload = UdpPayload.Control(cmd))
        )
        pendingReliableCtrl[seq] = RetryItem(wire, System.currentTimeMillis())
        sendAsync(sock, wire)
    }

    private fun sendAsync(sock: DatagramSocket, wire: ByteArray) {
        scope.launch(Dispatchers.IO) {
            runCatching {
                sock.send(DatagramPacket(wire, wire.size))
                totalTxBytes.addAndGet(wire.size.toLong())
            }
        }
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
                handshakeUdp(host, port, trustToken, AuthKind.TrustedToken(clientId), initialConfig, true)
            } catch (e: Throwable) {
                if (password.isNotBlank()) {
                    handshakeUdp(host, port, password, AuthKind.Password, initialConfig, false)
                } else {
                    throw e
                }
            }
        } else {
            handshakeUdp(host, port, password, AuthKind.Password, initialConfig, false)
        }

        val (sock, sid, issuedToken, usedToken, peerInet) = attemptResult
        socketRef = sock
        sessionId = sid

        val localDesc = "${sock.localAddress.hostAddress}:${sock.localPort}"
        val peerDesc = "${peerInet.hostAddress}:$port"
        val linkMode = classifyLink(peerInet)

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

        val decodeJob = scope.launch(Dispatchers.Default) {
            var winStart = System.currentTimeMillis()
            var framesInWin = 0
            var prevRx = totalRxBytes.get()
            var prevTx = totalTxBytes.get()
            var canvasBmp: Bitmap? = null
            var canvasObj: Canvas? = null

            while (isActive && !stopFlag.get()) {
                val item = pendingVideo.getAndSet(null)
                if (item == null) {
                    delay(8)
                    continue
                }
                val (seq, vp) = item
                val patchBmp = BitmapFactory.decodeByteArray(vp.jpegData, 0, vp.jpegData.size)
                if (patchBmp != null) {
                    if (vp.frameKind == FRAME_KIND_KEYFRAME ||
                        canvasBmp == null ||
                        canvasBmp.width != vp.encodedWidth ||
                        canvasBmp.height != vp.encodedHeight
                    ) {
                        val nextCanvas = Bitmap.createBitmap(
                            vp.encodedWidth.coerceAtLeast(1),
                            vp.encodedHeight.coerceAtLeast(1),
                            Bitmap.Config.ARGB_8888,
                        )
                        val c = Canvas(nextCanvas)
                        c.drawBitmap(patchBmp, 0f, 0f, null)
                        patchBmp.recycle()
                        canvasBmp = nextCanvas
                        canvasObj = c
                    } else {
                        canvasObj?.drawBitmap(patchBmp, vp.rectX.toFloat(), vp.rectY.toFloat(), null)
                        patchBmp.recycle()
                    }

                    val snapshot = canvasBmp?.copy(Bitmap.Config.ARGB_8888, false)
                    framesInWin++
                    totalDecodedFrames++
                    val now = System.currentTimeMillis()
                    val elapsedMs = now - winStart
                    var cur = _state.value.copy(
                        captureWidth = vp.captureWidth,
                        captureHeight = vp.captureHeight,
                        frameSeq = seq,
                        frameBitmap = snapshot,
                        totalRxBytes = totalRxBytes.get(),
                        totalTxBytes = totalTxBytes.get(),
                    )
                    if (elapsedMs >= 1000L) {
                        val secs = elapsedMs / 1000f
                        val rxNow = totalRxBytes.get()
                        val txNow = totalTxBytes.get()
                        val fpsNow = framesInWin / secs
                        latestDecFps.set(fpsNow.toInt().coerceIn(0, 255))
                        cur = cur.copy(
                            fps = fpsNow,
                            lossPct = (latestLossPermille.get() / 10f).coerceIn(0f, 100f),
                            rxKbps = ((rxNow - prevRx) / 1024f) / secs,
                            txKbps = ((txNow - prevTx) / 1024f) / secs,
                        )
                        prevRx = rxNow
                        prevTx = txNow
                        framesInWin = 0
                        winStart = now
                    }
                    _state.value = cur
                }
            }
        }

        // Background Ping (1s) + Feedback (250ms) + Reliable ARQ retry (25ms)
        val controlJob = scope.launch(Dispatchers.IO) {
            var pingSeq = 0L
            var fbSeq = 0L
            var lastPingAt = 0L
            var lastFbAt = 0L
            var prevFbRx = totalRxBytes.get()

            while (isActive && !stopFlag.get()) {
                val now = System.currentTimeMillis()

                if (now - lastPingAt >= 1000L) {
                    pingSeq++
                    lastPingAt = now
                    val wire = UdpWireCodec.encodePacket(
                        UdpPacket(sessionId = sid, seq = pingSeq, payload = UdpPayload.Ping(now))
                    )
                    runCatching {
                        sock.send(DatagramPacket(wire, wire.size))
                        totalTxBytes.addAndGet(wire.size.toLong())
                    }
                }

                if (now - lastFbAt >= 250L || needKeyframe.get()) {
                    val dt = ((now - lastFbAt).coerceAtLeast(50L)) / 1000f
                    lastFbAt = now
                    fbSeq++
                    val rxNow = totalRxBytes.get()
                    val recvKbps = (((rxNow - prevFbRx) / 1024f) / dt).toInt().coerceIn(0, 65535)
                    prevFbRx = rxNow
                    val wire = UdpWireCodec.encodePacket(
                        UdpPacket(
                            sessionId = sid,
                            seq = fbSeq,
                            payload = UdpPayload.Feedback(
                                rttMs = latestRttMs.get().toInt().coerceIn(0, 65535),
                                lossPermille = latestLossPermille.get().coerceIn(0, 1000),
                                jitterMs = latestJitterMs.get().toInt().coerceIn(0, 65535),
                                recvKbps = recvKbps,
                                decodedFps = latestDecFps.get(),
                                needKeyframe = needKeyframe.getAndSet(false),
                            ),
                        )
                    )
                    runCatching {
                        sock.send(DatagramPacket(wire, wire.size))
                        totalTxBytes.addAndGet(wire.size.toLong())
                    }
                }

                for (map in listOf(pendingReliableInput, pendingReliableCtrl)) {
                    val it = map.entries.iterator()
                    while (it.hasNext()) {
                        val e = it.next().value
                        if (e.retries >= 6) {
                            it.remove()
                        } else if (now - e.lastSentMs >= 25L) {
                            e.lastSentMs = now
                            e.retries++
                            runCatching {
                                sock.send(DatagramPacket(e.wire, e.wire.size))
                                totalTxBytes.addAndGet(e.wire.size.toLong())
                            }
                        }
                    }
                }
                delay(20)
            }
        }

        val rxBuf = ByteArray(4096)
        val reassembler = FecFrameReassembler()
        var waitingForKeyframe = true
        var audioWinStart = System.currentTimeMillis()
        var audioWinBytes = 0L
        var prevRtt: Long? = null
        var lastRxAt = System.currentTimeMillis()

        sock.soTimeout = 2000
        while (!stopFlag.get()) {
            val dgram = DatagramPacket(rxBuf, rxBuf.size)
            try {
                sock.receive(dgram)
                lastRxAt = System.currentTimeMillis()
            } catch (_: SocketTimeoutException) {
                if (System.currentTimeMillis() - lastRxAt > 12000L) {
                    error("UDP 连接已超时（远端无响应）")
                }
                continue
            }

            val rxTotal = totalRxBytes.addAndGet(dgram.length.toLong())
            val pkt = runCatching {
                UdpWireCodec.decodePacket(dgram.data.copyOf(dgram.length))
            }.getOrNull() ?: continue
            if (pkt.sessionId != 0L && pkt.sessionId != sid) continue

            when (val p = pkt.payload) {
                is UdpPayload.VideoShard -> {
                    val res = reassembler.pushShard(pkt.seq, p)
                    totalDroppedFrames = reassembler.abandonedFrames
                    val expected = reassembler.completedFrames + reassembler.abandonedFrames
                    if (expected > 0) {
                        val permille = ((reassembler.abandonedFrames * 1000L) / expected).toInt().coerceIn(0, 1000)
                        latestLossPermille.set(permille)
                    }
                    if (res.hadGap) {
                        waitingForKeyframe = true
                        needKeyframe.set(true)
                    }
                    res.completed?.let { (fSeq, fullBytes) ->
                        val vp = runCatching { UdpWireCodec.decodeVideoFramePayload(fullBytes) }.getOrNull()
                        if (vp != null) {
                            if (waitingForKeyframe && vp.frameKind != FRAME_KIND_KEYFRAME) {
                                needKeyframe.set(true)
                            } else {
                                if (vp.frameKind == FRAME_KIND_KEYFRAME) waitingForKeyframe = false
                                pendingVideo.set(fSeq to vp)
                            }
                        }
                    }
                }
                is UdpPayload.AudioPacket -> {
                    val pcm = if (p.codec == AUDIO_CODEC_ADPCM) {
                        ImaAdpcmDecoder.decodeStereo(p.payload, p.sampleFrames)
                    } else {
                        p.payload
                    }
                    if (pcm.isNotEmpty()) {
                        audioPlayer.writePcm(p.sampleRate, 2, pcm)
                        audioWinBytes += pcm.size
                        val now = System.currentTimeMillis()
                        if (now - audioWinStart >= 1000L) {
                            val kbps = (audioWinBytes / 1024f) / ((now - audioWinStart) / 1000f)
                            _state.value = _state.value.copy(audioKbps = kbps, totalRxBytes = rxTotal)
                            audioWinBytes = 0L
                            audioWinStart = now
                        }
                    }
                }
                is UdpPayload.Pong -> {
                    val rtt = (System.currentTimeMillis() - p.timestampMs).coerceAtLeast(0L)
                    prevRtt?.let { latestJitterMs.set(abs(rtt - it)) }
                    prevRtt = rtt
                    latestRttMs.set(rtt)
                    rttSumMs += rtt
                    rttSamples++
                    _state.value = _state.value.copy(rttMs = rtt, totalRxBytes = rxTotal)
                }
                is UdpPayload.Ack -> {
                    val map = when (p.channel) {
                        ACK_CHANNEL_INPUT -> pendingReliableInput
                        ACK_CHANNEL_CONTROL -> pendingReliableCtrl
                        else -> null
                    }
                    if (map != null) {
                        map.remove(p.ackSeq)
                        for (bit in 0 until 32) {
                            if (((p.ackMask ushr bit) and 1L) != 0L) {
                                map.remove(p.ackSeq - (bit + 1))
                            }
                        }
                    }
                }
                is UdpPayload.Control -> when (val cmd = p.cmd) {
                    is ControlCmd.PrivacyScreenState -> {
                        _state.value = _state.value.copy(
                            privacyScreenActive = cmd.enabled,
                            totalRxBytes = rxTotal,
                        )
                    }
                    is ControlCmd.Notice -> {
                        _state.value = _state.value.copy(noticeText = cmd.text, totalRxBytes = rxTotal)
                    }
                    ControlCmd.Disconnect -> break
                    else -> {}
                }
                else -> {}
            }
        }

        decodeJob.cancel()
        controlJob.cancel()
    }

    private data class HandshakeOk(
        val socket: DatagramSocket,
        val sessionId: Long,
        val issuedTrustToken: String?,
        val usedToken: Boolean,
        val peerInet: InetAddress,
    )

    private fun handshakeUdp(
        host: String,
        port: Int,
        secret: String,
        authKind: AuthKind,
        initialConfig: StreamConfig,
        usedToken: Boolean,
    ): HandshakeOk {
        val peerInet = InetAddress.getByName(host)
        val sock = DatagramSocket()
        sock.receiveBufferSize = 2 * 1024 * 1024
        sock.sendBufferSize = 2 * 1024 * 1024
        sock.connect(peerInet, port)
        sock.soTimeout = 350

        val clientNonce = ByteArray(8) { (it * 31 + 7).toByte() }
        val helloWire = UdpWireCodec.encodePacket(
            UdpPacket(
                sessionId = 0L,
                seq = 1L,
                payload = UdpPayload.AuthHello(PROTOCOL_VERSION, false, clientNonce),
            )
        )

        val buf = ByteArray(2048)
        var sid = 0L
        var challengeNonce: ByteArray? = null
        val helloDeadline = System.currentTimeMillis() + 6000L
        while (System.currentTimeMillis() < helloDeadline && challengeNonce == null) {
            sock.send(DatagramPacket(helloWire, helloWire.size))
            totalTxBytes.addAndGet(helloWire.size.toLong())
            try {
                val p = DatagramPacket(buf, buf.size)
                sock.receive(p)
                totalRxBytes.addAndGet(p.length.toLong())
                val pkt = UdpWireCodec.decodePacket(p.data.copyOf(p.length))
                when (val payload = pkt.payload) {
                    is UdpPayload.AuthChallenge -> {
                        if (!payload.probeOnly) {
                            if (payload.protoVer != PROTOCOL_VERSION) {
                                sock.close()
                                error("协议版本不兼容 (对端 v${payload.protoVer}, Android v$PROTOCOL_VERSION)")
                            }
                            _state.value = _state.value.copy(
                                hostName = payload.hostName,
                                captureWidth = payload.screenW,
                                captureHeight = payload.screenH,
                            )
                            sid = pkt.sessionId
                            challengeNonce = payload.nonce
                        }
                    }
                    is UdpPayload.AuthResult -> if (!payload.ok) {
                        sock.close()
                        error(payload.reason ?: "连接被拒绝")
                    }
                    else -> {}
                }
            } catch (_: SocketTimeoutException) {
            }
        }

        val nonce = challengeNonce ?: run {
            sock.close()
            error("UDP 握手超时，被控端无响应")
        }

        val hmac = HmacAuth.computeResponse(secret, nonce)
        val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
        val respWire = UdpWireCodec.encodePacket(
            UdpPacket(
                sessionId = sid,
                seq = 2L,
                payload = UdpPayload.AuthResponse(
                    protoVer = PROTOCOL_VERSION,
                    authKind = authKind,
                    initialConfig = initialConfig,
                    response = hmac,
                    clientId = clientId,
                    clientName = deviceName,
                ),
            )
        )

        val resDeadline = System.currentTimeMillis() + 6000L
        while (System.currentTimeMillis() < resDeadline) {
            sock.send(DatagramPacket(respWire, respWire.size))
            totalTxBytes.addAndGet(respWire.size.toLong())
            try {
                val p = DatagramPacket(buf, buf.size)
                sock.receive(p)
                totalRxBytes.addAndGet(p.length.toLong())
                val pkt = UdpWireCodec.decodePacket(p.data.copyOf(p.length))
                val payload = pkt.payload
                if (payload is UdpPayload.AuthResult) {
                    if (!payload.ok) {
                        sock.close()
                        error(payload.reason ?: "鉴权失败")
                    }
                    return HandshakeOk(sock, sid, payload.issuedTrustToken, usedToken, peerInet)
                }
            } catch (_: SocketTimeoutException) {
            }
        }
        sock.close()
        error("等待鉴权结果超时")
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
        if (addr.isLoopbackAddress) return "本机回环 (Loopback UDP)"
        val bytes = addr.address
        if (bytes.size == 4) {
            val a = bytes[0].toInt() and 0xFF
            val b = bytes[1].toInt() and 0xFF
            if (a == 100 && b in 64..127) return "Tailscale / 虚拟专网 (UDP)"
            if (a == 10 || (a == 192 && b == 168) || (a == 172 && b in 16..31)) {
                return "局域网直连 (LAN Direct UDP)"
            }
        }
        return "公网直连 (Direct UDP)"
    }
}
