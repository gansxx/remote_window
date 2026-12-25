package com.gansxx.remotewindow

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.media.MediaCodec
import android.media.MediaFormat
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.view.Surface
import androidx.core.content.FileProvider
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.view.TextureRegistry
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.File
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.abs

class RemoteSessionPlugin(
    private val activity: Activity,
    private val engine: FlutterEngine,
) : MethodChannel.MethodCallHandler {

    private val channel = MethodChannel(engine.dartExecutor.binaryMessenger, "com.gansxx.remotewindow/native")
    private val diagnostics = DiagnosticsStore(activity.applicationContext)

    private var surfaceProducer: TextureRegistry.SurfaceProducer? = null
    private var legacyTextureEntry: TextureRegistry.SurfaceTextureEntry? = null
    private var renderSurface: Surface? = null

    private var sessionScope: CoroutineScope? = null
    private var sessionJob: Job? = null
    private val stopFlag = AtomicBoolean(true)
    private var socketRef: DatagramSocket? = null
    private var tcpSocketRef: Socket? = null
    private var sessionId = 0L
    private var txChannel: Channel<UdpPacket>? = null
    private var rawTxChannel: Channel<ByteArray>? = null
    private val clipboardManager: ClipboardManager? by lazy {
        activity.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
    }
    private var clipboardListener: ClipboardManager.OnPrimaryClipChangedListener? = null
    private val clipTransferSeq = AtomicLong(0L)
    private val clipReassembler = ClipboardReassembler()
    @Volatile private var clipboardSyncEnabled = true
    @Volatile private var lastClipboardHash = ""
    @Volatile private var isTcpSession = false

    private var mediaCodec: MediaCodec? = null
    private var codecW = 0
    private var codecH = 0
    private var jpegCanvas: Bitmap? = null
    private var jpegCanvasObj: Canvas? = null
    private val videoQueue = LinkedBlockingQueue<Pair<Long, DecodedVideoPayload>>(8)

    private val absSeq = AtomicLong(0L)
    private val relSeq = AtomicLong(0L)
    private val relHistory = ArrayDeque<MouseRelEntry>(4)
    private val reliableInSeq = AtomicLong(0L)
    private val reliableCtrlSeq = AtomicLong(0L)
    private data class RetryItem(val wire: ByteArray, var lastSentMs: Long, var retries: Int = 0)
    private val pendingReliableInput = ConcurrentHashMap<Long, RetryItem>()
    private val pendingReliableCtrl = ConcurrentHashMap<Long, RetryItem>()

    private val totalRxBytes = AtomicLong(0L)
    private val totalTxBytes = AtomicLong(0L)
    private val latestRttMs = AtomicLong(0L)
    private val latestJitterMs = AtomicLong(0L)
    private val latestLossPermille = AtomicInteger(0)
    private val latestDecFps = AtomicInteger(0)
    private val needKeyframe = AtomicBoolean(false)

    @Volatile private var phase = "Idle"
    @Volatile private var lastError: String? = null
    @Volatile private var hostName = ""
    @Volatile private var captureW = 0
    @Volatile private var captureH = 0
    @Volatile private var encodedW = 0
    @Volatile private var encodedH = 0
    @Volatile private var linkMode = ""
    @Volatile private var peerAddr = ""
    @Volatile private var fps = 0f
    @Volatile private var kbps = 0f
    @Volatile private var audioKbps = 0f
    @Volatile private var audioActive = false
    @Volatile private var privacyActive = false
    @Volatile private var issuedToken: String? = null
    @Volatile private var usedPasswordless = false
    @Volatile private var effectiveQuality = 70
    @Volatile private var fecGroupSize = 0
    @Volatile private var fecRecovered = 0L
    @Volatile private var abandonedFrames = 0L
    @Volatile private var codecMode = "H264"
    @Volatile private var protocolLabel = "UDP v4"
    @Volatile private var flickerCount = 0L
    @Volatile private var keyframeReqCount = 0L
    @Volatile private var keyframeStormCount = 0L
    @Volatile private var nackSentCount = 0L
    @Volatile private var freezeHoldCount = 0L
    @Volatile private var clipboardSyncCount = 0L
    @Volatile private var decodeP95Ms = 0f
    @Volatile private var renderMaxGapMs = 0
    @Volatile private var startTimeMs = 0L
    @Volatile private var totalDecodedFrames = 0L
    @Volatile private var rttSumMs = 0L
    @Volatile private var rttSamples = 0L
    private val pendingCodecFlush = AtomicBoolean(false)

    private var audioPlayer: AndroidAudioPlayer? = null

    init {
        channel.setMethodCallHandler(this)
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "initTexture" -> result.success(ensureTexture())
            "disposeTexture" -> {
                releaseTexture()
                result.success(true)
            }
            "connect" -> {
                val addr = call.argument<String>("addr") ?: ""
                val password = call.argument<String>("password") ?: ""
                val trustToken = call.argument<String>("trustToken")
                val clientId = call.argument<String>("clientId") ?: ""
                val quality = call.argument<Int>("quality") ?: 70
                val targetFps = call.argument<Int>("fps") ?: 30
                val scalePercent = call.argument<Int>("scalePercent") ?: 75
                val audioEnabled = call.argument<Boolean>("audioEnabled") ?: true
                val transportMode = (call.argument<String>("transportMode") ?: "udp").lowercase()
                val clipboardSync = call.argument<Boolean>("clipboardSync") ?: true
                startSession(
                    addr,
                    password,
                    trustToken,
                    clientId,
                    StreamConfig(quality, targetFps, scalePercent, audioEnabled),
                    transportMode == "tcp",
                    clipboardSync,
                )
                result.success(true)
            }
            "sendClipboardText" -> {
                val text = call.argument<String>("text") ?: ""
                sendClipboardText(text, force = true)
                result.success(true)
            }
            "setClipboardSync" -> {
                val enabled = call.argument<Boolean>("enabled") ?: true
                clipboardSyncEnabled = enabled
                result.success(true)
            }
            "syncClipboardNow" -> {
                pushLocalClipboardIfChanged(force = false)
                result.success(true)
            }
            "disconnect" -> {
                disconnectSession()
                result.success(true)
            }
            "getClientStatus" -> result.success(buildStatusJson())
            "sendMouseAbs" -> {
                val x = (call.argument<Double>("x") ?: 0.0).toFloat()
                val y = (call.argument<Double>("y") ?: 0.0).toFloat()
                enqueueInput(InputEvent.MouseMove(x, y))
                result.success(true)
            }
            "sendMouseRel" -> {
                val dx = call.argument<Int>("dx") ?: 0
                val dy = call.argument<Int>("dy") ?: 0
                enqueueInput(InputEvent.MouseMoveRel(dx, dy))
                result.success(true)
            }
            "sendMouseBtn" -> {
                val btn = MouseBtn.fromWire(call.argument<Int>("button") ?: 0)
                val pressed = call.argument<Boolean>("pressed") ?: false
                enqueueInput(InputEvent.MouseButton(btn, pressed))
                result.success(true)
            }
            "sendMouseWheel" -> {
                val dx = (call.argument<Double>("dx") ?: 0.0).toFloat()
                val dy = (call.argument<Double>("dy") ?: 0.0).toFloat()
                enqueueInput(InputEvent.MouseWheel(dx, dy))
                result.success(true)
            }
            "sendKey" -> {
                val vk = call.argument<Int>("vk") ?: 0
                val pressed = call.argument<Boolean>("pressed") ?: false
                enqueueInput(InputEvent.Key(vk, pressed))
                result.success(true)
            }
            "releaseAllKeys" -> {
                enqueueInput(InputEvent.ReleaseAllKeys)
                result.success(true)
            }
            "updateConfig" -> {
                val cfg = StreamConfig(
                    jpegQuality = call.argument<Int>("quality") ?: 70,
                    targetFps = call.argument<Int>("fps") ?: 30,
                    scalePercent = call.argument<Int>("scalePercent") ?: 75,
                    audioEnabled = call.argument<Boolean>("audioEnabled") ?: true,
                ).sanitized()
                audioPlayer?.setMuted(!cfg.audioEnabled)
                sendReliableControl(ControlCmd.UpdateConfig(cfg))
                result.success(true)
            }
            "setPrivacyScreen" -> {
                val en = call.argument<Boolean>("enabled") ?: false
                sendReliableControl(ControlCmd.SetPrivacyScreen(en))
                result.success(true)
            }
            "lockWorkstation" -> {
                sendReliableControl(ControlCmd.LockRemoteWorkstation)
                result.success(true)
            }
            "requestKeyframe" -> {
                sendReliableControl(ControlCmd.RequestKeyframe)
                result.success(true)
            }
            "probeUdp" -> {
                val addr = call.argument<String>("addr") ?: ""
                val timeoutMs = call.argument<Int>("timeoutMs") ?: 1200
                CoroutineScope(Dispatchers.IO).launch {
                    val rtt = probeHost(addr, timeoutMs)
                    activity.runOnUiThread { result.success(rtt) }
                }
            }
            "probeTcp" -> {
                val addr = call.argument<String>("addr") ?: ""
                val timeoutMs = call.argument<Int>("timeoutMs") ?: 1200
                CoroutineScope(Dispatchers.IO).launch {
                    val rtt = probeTcpHost(addr, timeoutMs)
                    activity.runOnUiThread { result.success(rtt) }
                }
            }
            "getDiagnosticsJson" -> {
                val max = call.argument<Int>("max") ?: 200
                result.success(diagnostics.recentEventsJson(max))
            }
            "getSessionsJson" -> {
                val max = call.argument<Int>("max") ?: 100
                result.success(diagnostics.recentSessionsJson(max))
            }
            "getLogsPath" -> result.success(diagnostics.diagnosticsFile.absolutePath)
            "clearDiagnostics" -> {
                diagnostics.clearDiagnostics()
                result.success(true)
            }
            "clearSessions" -> {
                diagnostics.clearSessions()
                result.success(true)
            }
            "saveSessionLog" -> {
                val enabled = call.argument<Boolean>("enabled") ?: true
                if (enabled && totalRxBytes.get() > 0L) {
                    diagnostics.appendSessionLog(buildSessionLogJson())
                }
                result.success(true)
            }
            "canRequestPackageInstalls" -> {
                val ok = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    activity.packageManager.canRequestPackageInstalls()
                } else {
                    true
                }
                result.success(ok)
            }
            "openInstallPermissionSettings" -> {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    val intent = Intent(
                        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:${activity.packageName}"),
                    )
                    activity.startActivity(intent)
                }
                result.success(true)
            }
            "installApk" -> {
                val path = call.argument<String>("filePath") ?: ""
                val ok = installApk(path)
                result.success(ok)
            }
            "getUpdatesDir" -> {
                val dir = File(activity.cacheDir, "updates").apply { mkdirs() }
                result.success(dir.absolutePath)
            }
            else -> result.notImplemented()
        }
    }

    private fun ensureTexture(): Long {
        if (surfaceProducer != null) return surfaceProducer!!.id()
        if (legacyTextureEntry != null) return legacyTextureEntry!!.id()

        return try {
            val prod = engine.renderer.createSurfaceProducer()
            prod.setCallback(object : TextureRegistry.SurfaceProducer.Callback {
                override fun onSurfaceAvailable() {
                    renderSurface = prod.surface
                    sendReliableControl(ControlCmd.RequestKeyframe)
                }

                override fun onSurfaceCleanup() {
                    releaseCodec()
                    renderSurface = null
                }
            })
            surfaceProducer = prod
            renderSurface = prod.surface
            prod.id()
        } catch (_: Throwable) {
            val entry = engine.renderer.createSurfaceTexture()
            legacyTextureEntry = entry
            renderSurface = Surface(entry.surfaceTexture())
            entry.id()
        }
    }

    private fun releaseTexture() {
        releaseCodec()
        renderSurface?.release()
        renderSurface = null
        surfaceProducer?.release()
        surfaceProducer = null
        legacyTextureEntry?.release()
        legacyTextureEntry = null
        jpegCanvas?.recycle()
        jpegCanvas = null
        jpegCanvasObj = null
    }

    private fun startSession(
        rawAddr: String,
        password: String,
        trustToken: String?,
        clientId: String,
        config: StreamConfig,
        useTcp: Boolean,
        clipboardSync: Boolean,
    ) {
        disconnectSession()
        stopFlag.set(false)
        isTcpSession = useTcp
        clipboardSyncEnabled = clipboardSync
        protocolLabel = if (useTcp) "TCP v4" else "UDP v4"
        phase = "Connecting"
        lastError = null
        peerAddr = rawAddr
        startTimeMs = System.currentTimeMillis()
        totalRxBytes.set(0L)
        totalTxBytes.set(0L)
        totalDecodedFrames = 0L
        flickerCount = 0L
        keyframeReqCount = 0L
        keyframeStormCount = 0L
        nackSentCount = 0L
        freezeHoldCount = 0L
        clipboardSyncCount = 0L
        fecRecovered = 0L
        abandonedFrames = 0L
        renderMaxGapMs = 0
        decodeP95Ms = 0f
        rttSumMs = 0L
        rttSamples = 0L
        lastClipboardHash = ""
        pendingCodecFlush.set(false)
        videoQueue.clear()
        pendingReliableInput.clear()
        pendingReliableCtrl.clear()
        audioPlayer = AndroidAudioPlayer(!config.audioEnabled)
        registerClipboardListener()

        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        sessionScope = scope
        val pktCh = Channel<UdpPacket>(Channel.UNLIMITED)
        val wireCh = Channel<ByteArray>(Channel.UNLIMITED)
        txChannel = pktCh
        rawTxChannel = wireCh

        sessionJob = scope.launch {
            try {
                if (useTcp) {
                    runTcpSession(scope, pktCh, rawAddr, password, trustToken, clientId, config.sanitized())
                } else {
                    runSession(scope, wireCh, rawAddr, password, trustToken, clientId, config.sanitized())
                }
            } catch (t: Throwable) {
                if (!stopFlag.get()) {
                    lastError = t.message ?: "连接失败"
                    phase = "Disconnected"
                }
            } finally {
                unregisterClipboardListener()
                releaseCodec()
                audioPlayer?.release()
                runCatching { socketRef?.close() }
                socketRef = null
                runCatching { tcpSocketRef?.close() }
                tcpSocketRef = null
                pktCh.close()
                wireCh.close()
            }
        }
    }

    private fun disconnectSession() {
        unregisterClipboardListener()
        if (!stopFlag.getAndSet(true)) {
            val sid = sessionId
            val discPkt = UdpPacket(sessionId = sid, seq = reliableCtrlSeq.incrementAndGet(), payload = UdpPayload.Control(ControlCmd.Disconnect))
            if (isTcpSession) {
                txChannel?.trySend(discPkt)
            } else {
                socketRef?.let { sock ->
                    runCatching {
                        val wire = UdpWireCodec.encodePacket(discPkt)
                        rawTxChannel?.trySend(wire)
                        sock.send(DatagramPacket(wire, wire.size))
                    }
                }
            }
        }
        sessionJob?.cancel()
        sessionJob = null
        sessionScope = null
        txChannel?.close()
        txChannel = null
        rawTxChannel?.close()
        rawTxChannel = null
        runCatching { socketRef?.close() }
        socketRef = null
        runCatching { tcpSocketRef?.close() }
        tcpSocketRef = null
        releaseCodec()
        audioPlayer?.release()
        audioPlayer = null
        if (phase != "Disconnected") {
            phase = "Disconnected"
        }
    }

    private fun registerClipboardListener() {
        activity.runOnUiThread {
            unregisterClipboardListenerInternal()
            val mgr = clipboardManager ?: return@runOnUiThread
            val listener = ClipboardManager.OnPrimaryClipChangedListener {
                if (!stopFlag.get() && clipboardSyncEnabled) {
                    pushLocalClipboardIfChanged(force = false)
                }
            }
            clipboardListener = listener
            runCatching { mgr.addPrimaryClipChangedListener(listener) }
        }
    }

    private fun unregisterClipboardListener() {
        activity.runOnUiThread { unregisterClipboardListenerInternal() }
    }

    private fun unregisterClipboardListenerInternal() {
        val listener = clipboardListener ?: return
        runCatching { clipboardManager?.removePrimaryClipChangedListener(listener) }
        clipboardListener = null
    }

    private fun pushLocalClipboardIfChanged(force: Boolean) {
        if (stopFlag.get() || !clipboardSyncEnabled) return
        activity.runOnUiThread {
            val clip = runCatching { clipboardManager?.primaryClip }.getOrNull() ?: return@runOnUiThread
            if (clip.itemCount <= 0) return@runOnUiThread
            val text = clip.getItemAt(0)?.coerceToText(activity)?.toString() ?: return@runOnUiThread
            if (text.isEmpty()) return@runOnUiThread
            sendClipboardText(text, force = force)
        }
    }

    private fun sendClipboardText(text: String, force: Boolean) {
        if (text.isEmpty() || (!force && !clipboardSyncEnabled)) return
        val hash = ClipboardCodec.sha256Hex(text)
        if (!force && hash == lastClipboardHash) return
        lastClipboardHash = hash
        val transferId = clipTransferSeq.incrementAndGet()
        val chunks = ClipboardCodec.splitChunks(text)
        for ((idx, total, data) in chunks) {
            sendReliableControl(ControlCmd.ClipboardChunk(transferId, idx, total, data))
        }
        clipboardSyncCount++
    }

    private fun applyRemoteClipboard(text: String) {
        if (!clipboardSyncEnabled) return
        val hash = ClipboardCodec.sha256Hex(text)
        if (hash == lastClipboardHash) return
        lastClipboardHash = hash
        clipboardSyncCount++
        activity.runOnUiThread {
            runCatching {
                clipboardManager?.setPrimaryClip(ClipData.newPlainText("remote_window", text))
            }
        }
    }

    private fun sendPacket(pkt: UdpPacket) {
        if (isTcpSession) {
            txChannel?.trySend(pkt)
        } else {
            val wire = UdpWireCodec.encodePacket(pkt)
            rawTxChannel?.trySend(wire)
        }
    }

    private fun enqueueInput(event: InputEvent) {
        val sid = sessionId
        when (event) {
            is InputEvent.MouseMove -> {
                val seq = absSeq.incrementAndGet()
                sendPacket(
                    UdpPacket(
                        sessionId = sid,
                        seq = seq,
                        payload = UdpPayload.MouseAbs(UdpWireCodec.normToU16(event.x), UdpWireCodec.normToU16(event.y)),
                    )
                )
            }
            is InputEvent.MouseMoveRel -> {
                if (event.dx == 0 && event.dy == 0) return
                val seq = relSeq.incrementAndGet()
                val deltas: List<MouseRelEntry>
                synchronized(relHistory) {
                    relHistory.addLast(MouseRelEntry(seq, event.dx.coerceIn(-32767, 32767).toShort(), event.dy.coerceIn(-32767, 32767).toShort()))
                    while (relHistory.size > 4) relHistory.removeFirst()
                    deltas = relHistory.toList()
                }
                sendPacket(UdpPacket(sessionId = sid, seq = seq, payload = UdpPayload.MouseRel(deltas)))
            }
            else -> {
                val seq = reliableInSeq.incrementAndGet()
                val pkt = UdpPacket(sessionId = sid, seq = seq, payload = UdpPayload.InputReliable(event))
                if (isTcpSession) {
                    txChannel?.trySend(pkt)
                } else {
                    val wire = UdpWireCodec.encodePacket(pkt)
                    pendingReliableInput[seq] = RetryItem(wire, System.currentTimeMillis())
                    rawTxChannel?.trySend(wire)
                }
            }
        }
    }

    private fun sendReliableControl(cmd: ControlCmd) {
        val seq = reliableCtrlSeq.incrementAndGet()
        val pkt = UdpPacket(sessionId = sessionId, seq = seq, payload = UdpPayload.Control(cmd))
        if (isTcpSession) {
            txChannel?.trySend(pkt)
        } else {
            val wire = UdpWireCodec.encodePacket(pkt)
            pendingReliableCtrl[seq] = RetryItem(wire, System.currentTimeMillis())
            rawTxChannel?.trySend(wire)
        }
    }

    private suspend fun runSession(
        scope: CoroutineScope,
        tx: Channel<ByteArray>,
        rawAddr: String,
        password: String,
        trustToken: String?,
        clientId: String,
        initialConfig: StreamConfig,
    ) {
        val (host, port) = parseHostPort(rawAddr)
        val hs = if (!trustToken.isNullOrBlank() && clientId.isNotBlank()) {
            try {
                handshakeUdp(host, port, trustToken, AuthKind.TrustedToken(clientId), clientId, initialConfig, true)
            } catch (e: Throwable) {
                if (password.isNotBlank()) {
                    handshakeUdp(host, port, password, AuthKind.Password, clientId, initialConfig, false)
                } else {
                    throw e
                }
            }
        } else {
            handshakeUdp(host, port, password, AuthKind.Password, clientId, initialConfig, false)
        }

        val (sock, sid, issuedTok, usedTok, peerInet) = hs
        socketRef = sock
        sessionId = sid
        issuedToken = issuedTok
        usedPasswordless = usedTok
        peerAddr = "${peerInet.hostAddress}:$port"
        linkMode = classifyLink(peerInet, "UDP")
        phase = "Connected"

        // Single strictly ordered TX coroutine eliminates MouseMove -> Down -> Up races!
        val txJob = scope.launch(Dispatchers.IO) {
            for (wire in tx) {
                runCatching {
                    sock.send(DatagramPacket(wire, wire.size))
                    totalTxBytes.addAndGet(wire.size.toLong())
                }
            }
        }

        val decodeJob = scope.launch(Dispatchers.Default) {
            runDecodeLoop()
        }

        val reassembler = FecFrameReassembler()
        val ctrlJob = scope.launch(Dispatchers.IO) {
            var pingSeq = 0L
            var fbSeq = 0L
            var nackSeq = 0L
            var lastPingAt = 0L
            var lastFbAt = 0L
            var lastNackAt = 0L
            var prevFbRx = totalRxBytes.get()

            while (isActive && !stopFlag.get()) {
                val now = System.currentTimeMillis()
                if (now - lastNackAt >= 12L) {
                    lastNackAt = now
                    val missing = reassembler.pendingNacks(now)
                    for ((fSeq, missShards) in missing) {
                        nackSeq++
                        nackSentCount++
                        val nackWire = UdpWireCodec.encodePacket(
                            UdpPacket(
                                sessionId = sid,
                                seq = nackSeq,
                                payload = UdpPayload.VideoNack(fSeq, missShards),
                            )
                        )
                        tx.trySend(nackWire)
                    }
                }
                if (now - lastPingAt >= 1000L) {
                    pingSeq++
                    lastPingAt = now
                    tx.trySend(UdpWireCodec.encodePacket(UdpPacket(sessionId = sid, seq = pingSeq, payload = UdpPayload.Ping(now))))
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
                    tx.trySend(wire)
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
                            tx.trySend(e.wire)
                        }
                    }
                }
                delay(12)
            }
        }

        val rxBuf = ByteArray(4096)
        var waitingForKeyframe = true
        var prevRtt: Long? = null
        var lastRxAt = System.currentTimeMillis()
        var audioWinStart = System.currentTimeMillis()
        var audioWinBytes = 0L
        val kfTimes = ArrayDeque<Long>()
        var lastKfReqAt = 0L
        var lastLossPct = 0f
        var lastBurstLogAt = 0L

        fun recordKfRequest(reason: String) {
            val now = System.currentTimeMillis()
            if (now - lastKfReqAt < 350L) return
            lastKfReqAt = now
            kfTimes.addLast(now)
            while (kfTimes.isNotEmpty() && now - kfTimes.first() > 2000L) kfTimes.removeFirst()
            keyframeReqCount++
            if (kfTimes.size >= 3) {
                keyframeStormCount++
                flickerCount++
                diagnostics.recordEvent(
                    "loss", "warn", "keyframe_storm",
                    "Keyframe storm (${kfTimes.size} requests in 2s): $reason",
                    mapOf("requests_in_2s" to kfTimes.size, "reason" to reason),
                )
            }
            needKeyframe.set(true)
        }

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

            totalRxBytes.addAndGet(dgram.length.toLong())
            val pkt = runCatching { UdpWireCodec.decodePacket(dgram.data.copyOf(dgram.length)) }.getOrNull() ?: continue
            if (pkt.sessionId != 0L && pkt.sessionId != sid) continue

            when (val p = pkt.payload) {
                is UdpPayload.VideoShard -> {
                    val res = reassembler.pushShard(pkt.seq, p)
                    fecRecovered = reassembler.fecRecoveredShards
                    abandonedFrames = reassembler.abandonedFrames
                    fecGroupSize = p.fecGroupSize
                    val expected = reassembler.completedFrames + reassembler.abandonedFrames
                    if (expected > 0) {
                        val lossPct = (reassembler.abandonedFrames * 100f / expected).coerceIn(0f, 100f)
                        latestLossPermille.set((lossPct * 10f).toInt().coerceIn(0, 1000))
                        val now = System.currentTimeMillis()
                        if (lossPct - lastLossPct > 5f && now - lastBurstLogAt >= 1000L) {
                            lastBurstLogAt = now
                            diagnostics.recordEvent(
                                "loss", "warn", "packet_loss_burst",
                                "Packet loss jumped from %.1f%% to %.1f%%".format(lastLossPct, lossPct),
                                mapOf("prev_loss_pct" to lastLossPct, "loss_pct" to lossPct, "abandoned_frames" to abandonedFrames),
                            )
                        }
                        lastLossPct = lossPct
                    }
                    if (res.hadGap) {
                        waitingForKeyframe = true
                        freezeHoldCount++
                        recordKfRequest("frame_gap")
                    }
                    res.completed?.let { (fSeq, fullBytes) ->
                        val vp = runCatching { UdpWireCodec.decodeVideoFramePayload(fullBytes) }.getOrNull()
                        if (vp != null) {
                            val isKey = vp.frameKind == FRAME_KIND_KEYFRAME || vp.frameKind == FRAME_KIND_H264_IDR
                            val isH264 = vp.frameKind == FRAME_KIND_H264_IDR || vp.frameKind == FRAME_KIND_H264_INTER
                            codecMode = if (isH264) "H264" else "JPEG"
                            effectiveQuality = vp.effectiveQuality
                            if (waitingForKeyframe && !isKey) {
                                // Strict freeze-hold: keep displaying last good frame on Surface!
                                freezeHoldCount++
                                recordKfRequest("waiting_idr")
                            } else {
                                if (isKey) {
                                    if (waitingForKeyframe) pendingCodecFlush.set(true)
                                    waitingForKeyframe = false
                                    videoQueue.clear()
                                } else if (videoQueue.remainingCapacity() == 0) {
                                    videoQueue.clear()
                                    waitingForKeyframe = true
                                    freezeHoldCount++
                                    flickerCount++
                                    diagnostics.recordEvent("flicker", "warn", "flicker_suspect", "Decode queue overflow; requesting IDR", mapOf("reason" to "queue_overflow"))
                                    recordKfRequest("queue_overflow")
                                    return@let
                                }
                                videoQueue.offer(fSeq to vp)
                            }
                        }
                    }
                }
                is UdpPayload.AudioPacket -> {
                    val pcm = if (p.codec == AUDIO_CODEC_ADPCM) ImaAdpcmDecoder.decodeStereo(p.payload, p.sampleFrames) else p.payload
                    if (pcm.isNotEmpty()) {
                        audioActive = true
                        audioPlayer?.writePcm(p.sampleRate, 2, pcm)
                        audioWinBytes += pcm.size
                        val now = System.currentTimeMillis()
                        if (now - audioWinStart >= 1000L) {
                            audioKbps = (audioWinBytes / 1024f) / ((now - audioWinStart) / 1000f)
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
                }
                is UdpPayload.Ack -> {
                    val map = when (p.channel) {
                        ACK_CHANNEL_INPUT -> pendingReliableInput
                        ACK_CHANNEL_CONTROL -> pendingReliableCtrl
                        else -> null
                    }
                    map?.remove(p.ackSeq)
                    if (map != null) {
                        for (bit in 0 until 32) {
                            if (((p.ackMask ushr bit) and 1L) != 0L) map.remove(p.ackSeq - (bit + 1))
                        }
                    }
                }
                is UdpPayload.Control -> when (val cmd = p.cmd) {
                    is ControlCmd.PrivacyScreenState -> privacyActive = cmd.enabled
                    is ControlCmd.ClipboardChunk -> {
                        val full = clipReassembler.pushChunk(cmd.transferId, cmd.chunkIdx, cmd.totalChunks, cmd.data)
                        if (full != null) applyRemoteClipboard(full)
                    }
                    ControlCmd.Disconnect -> break
                    else -> {}
                }
                else -> {}
            }
        }

        decodeJob.cancel()
        ctrlJob.cancel()
        txJob.cancel()
    }

    private suspend fun runTcpSession(
        scope: CoroutineScope,
        tx: Channel<UdpPacket>,
        rawAddr: String,
        password: String,
        trustToken: String?,
        clientId: String,
        initialConfig: StreamConfig,
    ) {
        val (host, port) = parseHostPort(rawAddr)
        val hs = if (!trustToken.isNullOrBlank() && clientId.isNotBlank()) {
            try {
                handshakeTcp(host, port, trustToken, AuthKind.TrustedToken(clientId), clientId, initialConfig, true)
            } catch (e: Throwable) {
                if (password.isNotBlank()) {
                    handshakeTcp(host, port, password, AuthKind.Password, clientId, initialConfig, false)
                } else {
                    throw e
                }
            }
        } else {
            handshakeTcp(host, port, password, AuthKind.Password, clientId, initialConfig, false)
        }

        val (sock, input, output, sid, issuedTok, usedTok, peerInet) = hs
        tcpSocketRef = sock
        sessionId = sid
        issuedToken = issuedTok
        usedPasswordless = usedTok
        peerAddr = "${peerInet.hostAddress}:$port"
        linkMode = classifyLink(peerInet, "TCP")
        protocolLabel = "TCP v4"
        latestLossPermille.set(0)
        fecGroupSize = 0
        phase = "Connected"

        val txJob = scope.launch(Dispatchers.IO) {
            for (pkt in tx) {
                runCatching {
                    UdpWireCodec.writeFramedPacket(output, pkt)
                    totalTxBytes.addAndGet(32L)
                }.onFailure {
                    if (!stopFlag.get()) {
                        lastError = it.message ?: "TCP 发送失败"
                        stopFlag.set(true)
                    }
                }
            }
        }

        val decodeJob = scope.launch(Dispatchers.Default) {
            runDecodeLoop()
        }

        val ctrlJob = scope.launch(Dispatchers.IO) {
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
                    tx.trySend(UdpPacket(sessionId = sid, seq = pingSeq, payload = UdpPayload.Ping(now)))
                }
                if (now - lastFbAt >= 250L || needKeyframe.get()) {
                    val dt = ((now - lastFbAt).coerceAtLeast(50L)) / 1000f
                    lastFbAt = now
                    fbSeq++
                    val rxNow = totalRxBytes.get()
                    val recvKbps = (((rxNow - prevFbRx) / 1024f) / dt).toInt().coerceIn(0, 65535)
                    prevFbRx = rxNow
                    tx.trySend(
                        UdpPacket(
                            sessionId = sid,
                            seq = fbSeq,
                            payload = UdpPayload.Feedback(
                                rttMs = latestRttMs.get().toInt().coerceIn(0, 65535),
                                lossPermille = 0,
                                jitterMs = latestJitterMs.get().toInt().coerceIn(0, 65535),
                                recvKbps = recvKbps,
                                decodedFps = latestDecFps.get(),
                                needKeyframe = needKeyframe.getAndSet(false),
                            ),
                        )
                    )
                }
                delay(25)
            }
        }

        val reassembler = FecFrameReassembler()
        var waitingForKeyframe = true
        var prevRtt: Long? = null
        var audioWinStart = System.currentTimeMillis()
        var audioWinBytes = 0L

        sock.soTimeout = 12000
        while (!stopFlag.get()) {
            val pkt = try {
                UdpWireCodec.readFramedPacket(input)
            } catch (e: Throwable) {
                if (!stopFlag.get()) error("TCP 连接中断：${e.message}")
                break
            }
            when (val p = pkt.payload) {
                is UdpPayload.VideoShard -> {
                    totalRxBytes.addAndGet(p.data.size.toLong())
                    val res = reassembler.pushShard(pkt.seq, p)
                    res.completed?.let { (fSeq, fullBytes) ->
                        val vp = runCatching { UdpWireCodec.decodeVideoFramePayload(fullBytes) }.getOrNull()
                        if (vp != null) {
                            val isKey = vp.frameKind == FRAME_KIND_KEYFRAME || vp.frameKind == FRAME_KIND_H264_IDR
                            val isH264 = vp.frameKind == FRAME_KIND_H264_IDR || vp.frameKind == FRAME_KIND_H264_INTER
                            codecMode = if (isH264) "H264" else "JPEG"
                            effectiveQuality = vp.effectiveQuality
                            if (waitingForKeyframe && !isKey) {
                                needKeyframe.set(true)
                            } else {
                                if (isKey) {
                                    if (waitingForKeyframe) pendingCodecFlush.set(true)
                                    waitingForKeyframe = false
                                    videoQueue.clear()
                                } else if (videoQueue.remainingCapacity() == 0) {
                                    videoQueue.clear()
                                    waitingForKeyframe = true
                                    freezeHoldCount++
                                    needKeyframe.set(true)
                                    return@let
                                }
                                videoQueue.offer(fSeq to vp)
                            }
                        }
                    }
                }
                is UdpPayload.AudioPacket -> {
                    totalRxBytes.addAndGet(p.payload.size.toLong())
                    val pcm = if (p.codec == AUDIO_CODEC_ADPCM) ImaAdpcmDecoder.decodeStereo(p.payload, p.sampleFrames) else p.payload
                    if (pcm.isNotEmpty()) {
                        audioActive = true
                        audioPlayer?.writePcm(p.sampleRate, 2, pcm)
                        audioWinBytes += pcm.size
                        val now = System.currentTimeMillis()
                        if (now - audioWinStart >= 1000L) {
                            audioKbps = (audioWinBytes / 1024f) / ((now - audioWinStart) / 1000f)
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
                }
                is UdpPayload.Control -> when (val cmd = p.cmd) {
                    is ControlCmd.PrivacyScreenState -> privacyActive = cmd.enabled
                    is ControlCmd.ClipboardChunk -> {
                        val full = clipReassembler.pushChunk(cmd.transferId, cmd.chunkIdx, cmd.totalChunks, cmd.data)
                        if (full != null) applyRemoteClipboard(full)
                    }
                    ControlCmd.Disconnect -> break
                    else -> {}
                }
                else -> {}
            }
        }

        decodeJob.cancel()
        ctrlJob.cancel()
        txJob.cancel()
    }

    private fun runDecodeLoop() {
        var winStart = System.currentTimeMillis()
        var framesInWin = 0
        var bytesInWin = 0L
        var lastFrameOutAt = 0L
        var lastGapWarnAt = 0L
        val decodeRing = ArrayDeque<Float>(120)
        val bufferInfo = MediaCodec.BufferInfo()

        while (!stopFlag.get()) {
            val item = videoQueue.poll(100, TimeUnit.MILLISECONDS) ?: continue
            val (seq, vp) = item
            val startNs = System.nanoTime()
            var rendered = false

            when (vp.frameKind) {
                FRAME_KIND_H264_IDR, FRAME_KIND_H264_INTER -> {
                    val surface = renderSurface ?: continue
                    if (vp.frameKind == FRAME_KIND_H264_IDR) {
                        if (mediaCodec == null || codecW != vp.encodedWidth || codecH != vp.encodedHeight) {
                            initMediaCodec(vp.encodedWidth, vp.encodedHeight, surface, vp.data)
                            pendingCodecFlush.set(false)
                        } else if (pendingCodecFlush.getAndSet(false)) {
                            runCatching { mediaCodec?.flush() }
                        }
                    }
                    val codec = mediaCodec ?: continue
                    try {
                        val inIdx = codec.dequeueInputBuffer(10_000)
                        if (inIdx >= 0) {
                            val inBuf = codec.getInputBuffer(inIdx)
                            inBuf?.clear()
                            inBuf?.put(vp.data)
                            codec.queueInputBuffer(inIdx, 0, vp.data.size, seq * 33_333L, 0)
                        }
                        var timeoutUs = 4_000L
                        while (true) {
                            val outIdx = codec.dequeueOutputBuffer(bufferInfo, timeoutUs)
                            timeoutUs = 0L
                            if (outIdx >= 0) {
                                // Zero-copy direct GPU render onto SurfaceProducer's Surface!
                                codec.releaseOutputBuffer(outIdx, true)
                                rendered = true
                            } else if (outIdx == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED ||
                                outIdx == MediaCodec.INFO_OUTPUT_BUFFERS_CHANGED
                            ) {
                                continue
                            } else {
                                break
                            }
                        }
                    } catch (e: Throwable) {
                        flickerCount++
                        freezeHoldCount++
                        diagnostics.recordEvent("flicker", "warn", "flicker_suspect", "MediaCodec error: ${e.message}", mapOf("reason" to "h264_decode_error"))
                        releaseCodec()
                        needKeyframe.set(true)
                    }
                }
                FRAME_KIND_KEYFRAME, FRAME_KIND_DIRTY_RECT -> {
                    val surface = renderSurface ?: continue
                    if (vp.frameKind == FRAME_KIND_DIRTY_RECT && (jpegCanvas == null || jpegCanvas?.width != vp.encodedWidth || jpegCanvas?.height != vp.encodedHeight)) {
                        flickerCount++
                        diagnostics.recordEvent("flicker", "warn", "flicker_suspect", "Dropped mismatched dirty-rect", mapOf("reason" to "dirty_rect_mismatch"))
                        needKeyframe.set(true)
                        continue
                    }
                    val patch = BitmapFactory.decodeByteArray(vp.data, 0, vp.data.size) ?: continue
                    if (vp.frameKind == FRAME_KIND_KEYFRAME || jpegCanvas == null || jpegCanvas?.width != vp.encodedWidth || jpegCanvas?.height != vp.encodedHeight) {
                        jpegCanvas?.recycle()
                        val bmp = Bitmap.createBitmap(vp.encodedWidth.coerceAtLeast(1), vp.encodedHeight.coerceAtLeast(1), Bitmap.Config.ARGB_8888)
                        val c = Canvas(bmp)
                        c.drawBitmap(patch, 0f, 0f, null)
                        jpegCanvas = bmp
                        jpegCanvasObj = c
                    } else {
                        jpegCanvasObj?.drawBitmap(patch, vp.rectX.toFloat(), vp.rectY.toFloat(), null)
                    }
                    patch.recycle()
                    runCatching {
                        val canvas = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) surface.lockHardwareCanvas() else surface.lockCanvas(null)
                        try {
                            jpegCanvas?.let { bmp ->
                                canvas.drawBitmap(bmp, null, android.graphics.Rect(0, 0, canvas.width, canvas.height), null)
                            }
                        } finally {
                            surface.unlockCanvasAndPost(canvas)
                        }
                        rendered = true
                    }
                }
            }

            if (rendered) {
                captureW = vp.captureWidth
                captureH = vp.captureHeight
                encodedW = vp.encodedWidth
                encodedH = vp.encodedHeight
                val decMs = (System.nanoTime() - startNs) / 1_000_000f
                if (decodeRing.size >= 120) decodeRing.removeFirst()
                decodeRing.addLast(decMs)

                val now = System.currentTimeMillis()
                if (lastFrameOutAt > 0L) {
                    val gap = (now - lastFrameOutAt).toInt()
                    if (gap <= 2000) {
                        if (gap > renderMaxGapMs) renderMaxGapMs = gap
                        if (gap > 120 && now - lastGapWarnAt >= 500L) {
                            lastGapWarnAt = now
                            flickerCount++
                            diagnostics.recordEvent(
                                "flicker", "warn", "flicker_suspect",
                                "Large render frame gap: ${gap}ms",
                                mapOf("render_gap_ms" to gap, "decode_ms" to decMs, "reason" to "render_gap"),
                            )
                        }
                    }
                }
                lastFrameOutAt = now
                framesInWin++
                totalDecodedFrames++
                bytesInWin += vp.data.size

                if (now - winStart >= 1000L) {
                    val secs = ((now - winStart) / 1000f).coerceAtLeast(0.001f)
                    fps = framesInWin / secs
                    latestDecFps.set(fps.toInt().coerceIn(0, 255))
                    kbps = (bytesInWin / 1024f) / secs
                    if (decodeRing.isNotEmpty()) {
                        val sorted = decodeRing.sorted()
                        val idx = ((sorted.size * 0.95f).toInt()).coerceIn(0, sorted.lastIndex)
                        decodeP95Ms = sorted[idx]
                    }
                    diagnostics.recordEvent(
                        "perf", "info", "perf_sample",
                        "Periodic 1s Android video perf sample",
                        mapOf(
                            "fps" to fps,
                            "rtt_ms" to latestRttMs.get(),
                            "loss_pct" to (latestLossPermille.get() / 10f),
                            "kbps" to kbps,
                            "decode_p95_ms" to decodeP95Ms,
                            "render_max_gap_ms" to renderMaxGapMs,
                            "codec_mode" to codecMode,
                            "fec_group_size" to fecGroupSize,
                            "flicker_event_count" to flickerCount,
                        ),
                    )
                    framesInWin = 0
                    bytesInWin = 0L
                    winStart = now
                }
            }
        }
    }

    private fun extractSpsPps(annexB: ByteArray): Pair<ByteArray, ByteArray>? {
        val starts = mutableListOf<Int>()
        var i = 0
        while (i + 3 < annexB.size) {
            if (annexB[i] == 0.toByte() && annexB[i + 1] == 0.toByte()) {
                if (annexB[i + 2] == 1.toByte()) {
                    starts.add(i)
                    i += 3
                    continue
                } else if (i + 3 < annexB.size && annexB[i + 2] == 0.toByte() && annexB[i + 3] == 1.toByte()) {
                    starts.add(i)
                    i += 4
                    continue
                }
            }
            i++
        }
        var sps: ByteArray? = null
        var pps: ByteArray? = null
        for (idx in starts.indices) {
            val s = starts[idx]
            val headerLen = if (s + 2 < annexB.size && annexB[s + 2] == 1.toByte()) 3 else 4
            val nalStart = s + headerLen
            if (nalStart >= annexB.size) continue
            val end = if (idx + 1 < starts.size) starts[idx + 1] else annexB.size
            val nalType = annexB[nalStart].toInt() and 0x1F
            if (nalType == 7) sps = annexB.copyOfRange(s, end)
            if (nalType == 8) pps = annexB.copyOfRange(s, end)
        }
        return if (sps != null && pps != null) sps to pps else null
    }

    private fun initMediaCodec(w: Int, h: Int, surface: Surface, initialData: ByteArray? = null) {
        releaseCodec()
        runCatching {
            surfaceProducer?.setSize(w, h)
            legacyTextureEntry?.surfaceTexture()?.setDefaultBufferSize(w, h)
            val codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
            val fmt = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, w, h)
            if (initialData != null) {
                extractSpsPps(initialData)?.let { (sps, pps) ->
                    fmt.setByteBuffer("csd-0", java.nio.ByteBuffer.wrap(sps))
                    fmt.setByteBuffer("csd-1", java.nio.ByteBuffer.wrap(pps))
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                fmt.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
            }
            codec.configure(fmt, surface, null, 0)
            codec.start()
            mediaCodec = codec
            codecW = w
            codecH = h
        }.onFailure { err ->
            diagnostics.recordEvent("codec", "error", "mediacodec_init_error", "MediaCodec init failed: ${err.message}")
            releaseCodec()
        }
    }

    private fun releaseCodec() {
        runCatching {
            mediaCodec?.stop()
            mediaCodec?.release()
        }
        mediaCodec = null
        codecW = 0
        codecH = 0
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
        clientId: String,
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
            UdpPacket(sessionId = 0L, seq = 1L, payload = UdpPayload.AuthHello(PROTOCOL_VERSION, false, clientNonce))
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
                    is UdpPayload.AuthChallenge -> if (!payload.probeOnly) {
                        if (payload.protoVer != PROTOCOL_VERSION) {
                            sock.close()
                            error("协议版本不兼容 (对端 v${payload.protoVer}, Android v$PROTOCOL_VERSION)")
                        }
                        hostName = payload.hostName
                        captureW = payload.screenW
                        captureH = payload.screenH
                        sid = pkt.sessionId
                        challengeNonce = payload.nonce
                    }
                    is UdpPayload.AuthResult -> if (!payload.ok) {
                        sock.close()
                        error(payload.reason ?: "连接被拒绝")
                    }
                    else -> {}
                }
            } catch (_: SocketTimeoutException) {}
        }

        val nonce = challengeNonce ?: run {
            sock.close()
            error("UDP 握手超时，被控端无响应")
        }

        val hmac = HmacAuth.computeResponse(secret, nonce)
        val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
        val respWire = UdpWireCodec.encodePacket(
            UdpPacket(
                flags = UDP_FLAG_SUPPORT_H264,
                sessionId = sid,
                seq = 2L,
                payload = UdpPayload.AuthResponse(PROTOCOL_VERSION, authKind, initialConfig, hmac, clientId, deviceName),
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
            } catch (_: SocketTimeoutException) {}
        }
        sock.close()
        error("等待鉴权结果超时")
    }

    private data class TcpHandshakeOk(
        val socket: Socket,
        val input: DataInputStream,
        val output: BufferedOutputStream,
        val sessionId: Long,
        val issuedTrustToken: String?,
        val usedToken: Boolean,
        val peerInet: InetAddress,
    )

    private fun handshakeTcp(
        host: String,
        port: Int,
        secret: String,
        authKind: AuthKind,
        clientId: String,
        initialConfig: StreamConfig,
        usedToken: Boolean,
    ): TcpHandshakeOk {
        val peerInet = InetAddress.getByName(host)
        val sock = Socket()
        sock.tcpNoDelay = true
        sock.receiveBufferSize = 2 * 1024 * 1024
        sock.sendBufferSize = 2 * 1024 * 1024
        sock.connect(InetSocketAddress(peerInet, port), 5000)
        sock.soTimeout = 6000
        val input = DataInputStream(BufferedInputStream(sock.getInputStream(), 65536))
        val output = BufferedOutputStream(sock.getOutputStream(), 65536)

        val clientNonce = ByteArray(8) { (it * 31 + 7).toByte() }
        UdpWireCodec.writeFramedPacket(
            output,
            UdpPacket(sessionId = 0L, seq = 1L, payload = UdpPayload.AuthHello(PROTOCOL_VERSION, false, clientNonce)),
        )
        val chalPkt = UdpWireCodec.readFramedPacket(input)
        val chal = chalPkt.payload
        if (chal !is UdpPayload.AuthChallenge) {
            sock.close()
            error("TCP 握手异常：未收到 AuthChallenge")
        }
        if (chal.protoVer != PROTOCOL_VERSION) {
            sock.close()
            error("协议版本不兼容 (对端 v${chal.protoVer}, Android v$PROTOCOL_VERSION)")
        }
        hostName = chal.hostName
        captureW = chal.screenW
        captureH = chal.screenH
        val sid = chalPkt.sessionId

        val hmac = HmacAuth.computeResponse(secret, chal.nonce)
        val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
        UdpWireCodec.writeFramedPacket(
            output,
            UdpPacket(
                flags = UDP_FLAG_SUPPORT_H264,
                sessionId = sid,
                seq = 2L,
                payload = UdpPayload.AuthResponse(PROTOCOL_VERSION, authKind, initialConfig, hmac, clientId, deviceName),
            ),
        )
        val resPkt = UdpWireCodec.readFramedPacket(input)
        val res = resPkt.payload
        if (res !is UdpPayload.AuthResult || !res.ok) {
            sock.close()
            error((res as? UdpPayload.AuthResult)?.reason ?: "TCP 鉴权失败")
        }
        return TcpHandshakeOk(sock, input, output, sid, res.issuedTrustToken, usedToken, peerInet)
    }

    private fun probeTcpHost(rawAddr: String, timeoutMs: Int): Long {
        return runCatching {
            val (host, port) = parseHostPort(rawAddr)
            val peer = InetAddress.getByName(host)
            Socket().use { sock ->
                sock.tcpNoDelay = true
                sock.connect(InetSocketAddress(peer, port), timeoutMs.coerceIn(200, 5000))
                sock.soTimeout = timeoutMs.coerceIn(200, 5000)
                val out = BufferedOutputStream(sock.getOutputStream())
                val inp = DataInputStream(BufferedInputStream(sock.getInputStream()))
                val t0 = System.currentTimeMillis()
                UdpWireCodec.writeFramedPacket(
                    out,
                    UdpPacket(sessionId = 0L, seq = 1L, payload = UdpPayload.AuthHello(PROTOCOL_VERSION, true, ByteArray(8))),
                )
                UdpWireCodec.readFramedPacket(inp)
                (System.currentTimeMillis() - t0).coerceAtLeast(1L)
            }
        }.getOrDefault(-1L)
    }

    private fun probeHost(rawAddr: String, timeoutMs: Int): Long {
        return runCatching {
            val (host, port) = parseHostPort(rawAddr)
            val peer = InetAddress.getByName(host)
            DatagramSocket().use { sock ->
                sock.soTimeout = timeoutMs.coerceIn(200, 5000)
                val hello = UdpWireCodec.encodePacket(
                    UdpPacket(sessionId = 0L, seq = 1L, payload = UdpPayload.AuthHello(PROTOCOL_VERSION, true, ByteArray(8)))
                )
                val t0 = System.currentTimeMillis()
                sock.send(DatagramPacket(hello, hello.size, peer, port))
                val buf = ByteArray(1024)
                val resp = DatagramPacket(buf, buf.size)
                sock.receive(resp)
                (System.currentTimeMillis() - t0).coerceAtLeast(1L)
            }
        }.getOrDefault(-1L)
    }

    private fun installApk(filePath: String): Boolean {
        return runCatching {
            val file = File(filePath)
            if (!file.exists()) return false
            val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", file)
            val intent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, "application/vnd.android.package-archive")
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            activity.startActivity(intent)
            true
        }.getOrDefault(false)
    }

    private fun buildStatusJson(): String {
        val o = JSONObject()
        o.put("phase", phase)
        o.put("error", lastError ?: JSONObject.NULL)
        o.put("host_name", hostName)
        o.put("capture_width", captureW)
        o.put("capture_height", captureH)
        o.put("encoded_width", encodedW)
        o.put("encoded_height", encodedH)
        o.put("link_mode", linkMode)
        o.put("local_addr", "")
        o.put("peer_addr", peerAddr)
        o.put("protocol_label", protocolLabel)
        o.put("fps", fps.toDouble())
        val dur = ((System.currentTimeMillis() - startTimeMs).coerceAtLeast(100L) / 1000f)
        o.put("avg_fps", (totalDecodedFrames / dur).toDouble())
        o.put("rtt_ms", if (rttSamples > 0) latestRttMs.get() else JSONObject.NULL)
        o.put("kbps", kbps.toDouble())
        o.put("rx_kbps", kbps.toDouble())
        o.put("tx_kbps", 0.0)
        o.put("loss_rate_pct", (latestLossPermille.get() / 10f).toDouble())
        o.put("effective_quality", effectiveQuality)
        o.put("fec_group_size", fecGroupSize)
        o.put("fec_recovered_shards", fecRecovered)
        o.put("dirty_rect_frames", 0)
        o.put("audio_active", audioActive)
        o.put("audio_kbps", audioKbps.toDouble())
        o.put("total_rx_bytes", totalRxBytes.get())
        o.put("total_tx_bytes", totalTxBytes.get())
        o.put("privacy_screen_active", privacyActive)
        o.put("issued_trust_token", issuedToken ?: JSONObject.NULL)
        o.put("used_passwordless_token", usedPasswordless)
        o.put("codec_mode", codecMode)
        o.put("flicker_event_count", flickerCount)
        o.put("black_frame_skipped_count", 0)
        o.put("keyframe_request_count", keyframeReqCount)
        o.put("keyframe_storm_count", keyframeStormCount)
        o.put("abandoned_frames", abandonedFrames)
        o.put("decode_p95_ms", decodeP95Ms.toDouble())
        o.put("render_max_gap_ms", renderMaxGapMs)
        o.put("nack_sent_count", nackSentCount)
        o.put("freeze_hold_count", freezeHoldCount)
        o.put("clipboard_sync_count", clipboardSyncCount)
        return o.toString()
    }

    private fun buildSessionLogJson(): String {
        val dur = ((System.currentTimeMillis() - startTimeMs).coerceAtLeast(100L) / 1000f)
        val o = JSONObject()
        o.put("started_at", "unix:${startTimeMs / 1000}")
        o.put("ended_at", "unix:${System.currentTimeMillis() / 1000}")
        o.put("duration_secs", dur.toDouble())
        o.put("host_name", hostName.ifBlank { peerAddr })
        o.put("peer_addr", peerAddr)
        o.put("link_mode", linkMode)
        o.put("avg_fps", (totalDecodedFrames / dur).toDouble())
        o.put("avg_loss_pct", (latestLossPermille.get() / 10f).toDouble())
        o.put("avg_rx_kbps", (totalRxBytes.get() / 1024.0) / dur)
        o.put("avg_tx_kbps", (totalTxBytes.get() / 1024.0) / dur)
        o.put("total_rx_bytes", totalRxBytes.get())
        o.put("total_tx_bytes", totalTxBytes.get())
        o.put("avg_rtt_ms", if (rttSamples > 0) (rttSumMs.toDouble() / rttSamples) else JSONObject.NULL)
        o.put("codec_mode", codecMode)
        o.put("flicker_event_count", flickerCount)
        o.put("black_frame_skipped_count", 0)
        o.put("dxgi_recreate_count", 0)
        o.put("gdi_fallback_count", 0)
        o.put("keyframe_request_count", keyframeReqCount)
        o.put("keyframe_storm_count", keyframeStormCount)
        o.put("fec_recovered_shards", fecRecovered)
        o.put("abandoned_frames", abandonedFrames)
        o.put("decode_p95_ms", decodeP95Ms.toDouble())
        o.put("render_max_gap_ms", renderMaxGapMs)
        o.put("input_reorder_count", 0)
        return o.toString()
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

    private fun classifyLink(addr: InetAddress, proto: String): String {
        if (addr.isLoopbackAddress) return "本机回环 (Loopback $proto)"
        val bytes = addr.address
        if (bytes.size == 4) {
            val a = bytes[0].toInt() and 0xFF
            val b = bytes[1].toInt() and 0xFF
            if (a == 100 && b in 64..127) return "Tailscale / 虚拟专网 ($proto)"
            if (a == 10 || (a == 192 && b == 168) || (a == 172 && b in 16..31)) {
                return "局域网直连 (LAN Direct $proto)"
            }
        }
        return "公网直连 (Direct $proto)"
    }

    fun dispose() {
        disconnectSession()
        releaseTexture()
        channel.setMethodCallHandler(null)
    }
}
