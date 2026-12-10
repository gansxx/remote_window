package com.gansxx.remotewindow.ui

import android.app.Activity
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Fullscreen
import androidx.compose.material.icons.filled.FullscreenExit
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material.icons.filled.VolumeOff
import androidx.compose.material.icons.filled.VolumeUp
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.gansxx.remotewindow.data.DeviceEntry
import com.gansxx.remotewindow.data.SessionLogEntry
import com.gansxx.remotewindow.data.SettingsStore
import com.gansxx.remotewindow.data.formatBytes
import com.gansxx.remotewindow.net.ConnectionPhase
import com.gansxx.remotewindow.net.RemoteClientSession
import com.gansxx.remotewindow.protocol.InputEvent
import com.gansxx.remotewindow.protocol.MouseBtn
import com.gansxx.remotewindow.protocol.StreamConfig
import kotlin.math.min
import kotlin.math.roundToInt

private val BgDark = Color(0xFF0B1120)
private val CardDark = Color(0xFF131C2E)
private val AccentBlue = Color(0xFF3B82F6)
private val AccentGreen = Color(0xFF10B981)
private val AccentAmber = Color(0xFFF59E0B)
private val AccentRed = Color(0xFFEF4444)

enum class MainTab {
    Connect,
    Devices,
    Logs,
    Settings,
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RemoteWindowRoot(store: SettingsStore) {
    var activeSession by remember { mutableStateOf<RemoteClientSession?>(null) }
    var activeTargetAddr by remember { mutableStateOf("") }
    var activePassword by remember { mutableStateOf("") }
    var activeConfig by remember {
        mutableStateOf(StreamConfig(jpegQuality = 70, targetFps = 30, scalePercent = 75, audioEnabled = store.isAudioEnabled()))
    }
    var errorBanner by remember { mutableStateOf<String?>(null) }

    var tab by remember { mutableStateOf(MainTab.Connect) }
    var devices by remember { mutableStateOf(store.loadDevices()) }
    var logs by remember { mutableStateOf(store.loadLogs()) }
    var audioDefault by remember { mutableStateOf(store.isAudioEnabled()) }
    var loggingEnabled by remember { mutableStateOf(store.isSessionLoggingEnabled()) }

    fun launchSession(addr: String, password: String, trustToken: String?, cfg: StreamConfig) {
        errorBanner = null
        store.setLastAddr(addr)
        val s = RemoteClientSession(
            rawAddr = addr,
            password = password,
            trustToken = trustToken,
            clientId = store.getOrCreateClientId(),
            initialConfig = cfg,
        )
        activeTargetAddr = addr
        activePassword = password
        activeConfig = cfg
        activeSession = s
        s.start(cfg)
    }

    val currentSession = activeSession
    if (currentSession != null) {
        ViewerScreen(
            session = currentSession,
            initialConfig = activeConfig,
            onConnected = { hostName, resolution, issuedToken ->
                store.upsertRecentDevice(
                    name = hostName,
                    addr = activeTargetAddr,
                    resolution = resolution,
                    password = activePassword.takeIf { it.isNotBlank() },
                    trustToken = issuedToken,
                )
                devices = store.loadDevices()
            },
            onDisconnect = { err ->
                val logEntry = currentSession.buildLogEntry()
                if (logEntry.totalRxBytes > 0) {
                    store.appendLog(logEntry)
                    logs = store.loadLogs()
                }
                currentSession.disconnect()
                activeSession = null
                errorBanner = err
            },
        )
        return
    }

    Scaffold(
        containerColor = BgDark,
        topBar = {
            TopAppBar(
                title = { Text("Remote Window", fontWeight = FontWeight.Bold) },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = CardDark,
                    titleContentColor = Color.White,
                ),
            )
        },
        bottomBar = {
            NavigationBar(containerColor = CardDark) {
                NavigationBarItem(
                    selected = tab == MainTab.Connect,
                    onClick = { tab = MainTab.Connect },
                    icon = { Icon(Icons.Default.Computer, null) },
                    label = { Text("连接") },
                )
                NavigationBarItem(
                    selected = tab == MainTab.Devices,
                    onClick = {
                        devices = store.loadDevices()
                        tab = MainTab.Devices
                    },
                    icon = { Icon(Icons.Default.Add, null) },
                    label = { Text("设备表") },
                )
                NavigationBarItem(
                    selected = tab == MainTab.Logs,
                    onClick = {
                        logs = store.loadLogs()
                        tab = MainTab.Logs
                    },
                    icon = { Icon(Icons.Default.History, null) },
                    label = { Text("日志") },
                )
                NavigationBarItem(
                    selected = tab == MainTab.Settings,
                    onClick = { tab = MainTab.Settings },
                    icon = { Icon(Icons.Default.Settings, null) },
                    label = { Text("设置") },
                )
            }
        },
    ) { padding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(16.dp),
        ) {
            when (tab) {
                MainTab.Connect -> ConnectTab(
                    defaultAddr = store.getLastAddr(),
                    defaultAudio = audioDefault,
                    errorBanner = errorBanner,
                    onConnect = { addr, pw, cfg ->
                        val existingToken = devices.firstOrNull {
                            it.addr.equals(addr.trim(), ignoreCase = true)
                        }?.trustToken
                        launchSession(addr, pw, existingToken, cfg)
                    },
                )
                MainTab.Devices -> DevicesTab(
                    devices = devices,
                    onAddDevice = { name, addr, pw ->
                        store.upsertRecentDevice(name, addr, null, pw.takeIf { it.isNotBlank() }, null)
                        devices = store.loadDevices()
                    },
                    onDeleteDevice = { id ->
                        val updated = devices.filterNot { it.id == id }
                        store.saveDevices(updated)
                        devices = updated
                    },
                    onConnectDevice = { dev ->
                        val cfg = StreamConfig(
                            jpegQuality = 70,
                            targetFps = 30,
                            scalePercent = 75,
                            audioEnabled = audioDefault,
                        )
                        if (dev.isPasswordless) {
                            launchSession(dev.addr, dev.savedPassword.orEmpty(), dev.trustToken, cfg)
                        } else {
                            store.setLastAddr(dev.addr)
                            errorBanner = "该设备尚未免密，请在连接页输入密码完成首次握手"
                            tab = MainTab.Connect
                        }
                    },
                )
                MainTab.Logs -> LogsTab(
                    logs = logs,
                    loggingEnabled = loggingEnabled,
                    onClear = {
                        store.clearLogs()
                        logs = emptyList()
                    },
                )
                MainTab.Settings -> SettingsTab(
                    audioDefault = audioDefault,
                    loggingEnabled = loggingEnabled,
                    onAudioChanged = {
                        audioDefault = it
                        store.setAudioEnabled(it)
                    },
                    onLoggingChanged = {
                        loggingEnabled = it
                        store.setSessionLoggingEnabled(it)
                    },
                )
            }
        }
    }
}

@Composable
private fun ConnectTab(
    defaultAddr: String,
    defaultAudio: Boolean,
    errorBanner: String?,
    onConnect: (String, String, StreamConfig) -> Unit,
) {
    var addr by remember { mutableStateOf(defaultAddr) }
    var password by remember { mutableStateOf("") }
    var showPw by remember { mutableStateOf(false) }
    var audioEnabled by remember { mutableStateOf(defaultAudio) }
    var scalePercent by remember { mutableStateOf(75) }

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Card(colors = CardDefaults.cardColors(containerColor = CardDark)) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text("连接 Windows 远程主机", fontSize = 18.sp, fontWeight = FontWeight.Bold, color = Color.White)
                OutlinedTextField(
                    value = addr,
                    onValueChange = { addr = it },
                    label = { Text("主机地址 (IP:端口)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    label = { Text("访问密码（已免密设备可留空）") },
                    singleLine = true,
                    visualTransformation = if (showPw) VisualTransformation.None else PasswordVisualTransformation(),
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(checked = showPw, onCheckedChange = { showPw = it })
                    Text("显示密码", color = Color.LightGray)
                    Spacer(Modifier.width(16.dp))
                    Checkbox(checked = audioEnabled, onCheckedChange = { audioEnabled = it })
                    Text("开启声音", color = Color.LightGray)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf(50, 75, 100).forEach { pct ->
                        FilterChip(
                            selected = scalePercent == pct,
                            onClick = { scalePercent = pct },
                            label = { Text("缩放 $pct%") },
                        )
                    }
                }
                Button(
                    onClick = {
                        onConnect(
                            addr.trim(),
                            password,
                            StreamConfig(70, 30, scalePercent, audioEnabled),
                        )
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = AccentBlue),
                    modifier = Modifier.fillMaxWidth().height(48.dp),
                ) {
                    Text("连接远程桌面", fontWeight = FontWeight.Bold)
                }

                if (!errorBanner.isNullOrBlank()) {
                    Text(errorBanner, color = AccentRed, fontSize = 13.sp)
                }
            }
        }
    }
}

@Composable
private fun DevicesTab(
    devices: List<DeviceEntry>,
    onAddDevice: (String, String, String) -> Unit,
    onDeleteDevice: (String) -> Unit,
    onConnectDevice: (DeviceEntry) -> Unit,
) {
    var name by remember { mutableStateOf("") }
    var addr by remember { mutableStateOf("") }
    var pw by remember { mutableStateOf("") }

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Card(colors = CardDefaults.cardColors(containerColor = CardDark)) {
            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("添加设备", fontWeight = FontWeight.Bold, color = Color.White)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = name,
                        onValueChange = { name = it },
                        label = { Text("名称") },
                        singleLine = true,
                        modifier = Modifier.weight(1f),
                    )
                    OutlinedTextField(
                        value = addr,
                        onValueChange = { addr = it },
                        label = { Text("IP:端口") },
                        singleLine = true,
                        modifier = Modifier.weight(1.3f),
                    )
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    OutlinedTextField(
                        value = pw,
                        onValueChange = { pw = it },
                        label = { Text("密码(可选)") },
                        singleLine = true,
                        visualTransformation = PasswordVisualTransformation(),
                        modifier = Modifier.weight(1f),
                    )
                    Button(
                        onClick = {
                            if (addr.isNotBlank()) {
                                onAddDevice(name.ifBlank { addr }, addr.trim(), pw)
                                name = ""
                                addr = ""
                                pw = ""
                            }
                        },
                        colors = ButtonDefaults.buttonColors(containerColor = AccentBlue),
                    ) {
                        Text("保存")
                    }
                }
            }
        }

        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            items(devices, key = { it.id }) { dev ->
                Card(colors = CardDefaults.cardColors(containerColor = CardDark)) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(dev.name, fontWeight = FontWeight.Bold, color = Color.White)
                            Text(dev.addr, color = Color.LightGray, fontSize = 13.sp)
                            val badge = if (dev.isPasswordless) "✓ 已免密" else "需首次输入密码"
                            val badgeColor = if (dev.isPasswordless) AccentGreen else AccentAmber
                            Text(
                                "$badge${dev.lastResolution?.let { " · $it" } ?: ""}",
                                color = badgeColor,
                                fontSize = 12.sp,
                            )
                        }
                        Button(
                            onClick = { onConnectDevice(dev) },
                            colors = ButtonDefaults.buttonColors(containerColor = AccentBlue),
                        ) {
                            Text("连接")
                        }
                        IconButton(onClick = { onDeleteDevice(dev.id) }) {
                            Icon(Icons.Default.Delete, contentDescription = "删除", tint = AccentRed)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LogsTab(
    logs: List<SessionLogEntry>,
    loggingEnabled: Boolean,
    onClear: () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                if (loggingEnabled) "会话统计日志（已开启）" else "会话统计日志（已在设置中关闭）",
                fontWeight = FontWeight.Bold,
                color = Color.White,
            )
            OutlinedButton(onClick = onClear) { Text("清空") }
        }
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            items(logs) { item ->
                Card(colors = CardDefaults.cardColors(containerColor = CardDark)) {
                    Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text("${item.hostName} (${item.peerAddr})", fontWeight = FontWeight.Bold, color = Color.White)
                        Text("链路: ${item.linkMode} · 时长: ${"%.1f".format(item.durationSecs)}s", color = Color.LightGray, fontSize = 12.sp)
                        Text(
                            "平均 ${"%.1f".format(item.avgFps)} FPS · Loss ${"%.2f".format(item.avgLossPct)}% · RTT ${item.avgRttMs?.let { "${"%.1f".format(it)}ms" } ?: "--"}",
                            color = AccentGreen,
                            fontSize = 12.sp,
                        )
                        Text(
                            "速率 ↓${"%.1f".format(item.avgRxKbps)} KB/s ↑${"%.1f".format(item.avgTxKbps)} KB/s · 总计 ↓${formatBytes(item.totalRxBytes)} ↑${formatBytes(item.totalTxBytes)}",
                            color = Color(0xFF93C5FD),
                            fontSize = 12.sp,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun SettingsTab(
    audioDefault: Boolean,
    loggingEnabled: Boolean,
    onAudioChanged: (Boolean) -> Unit,
    onLoggingChanged: (Boolean) -> Unit,
) {
    Card(colors = CardDefaults.cardColors(containerColor = CardDark)) {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Text("Android 客户端设置", fontWeight = FontWeight.Bold, fontSize = 17.sp, color = Color.White)
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Text("连接默认开启声音传输", color = Color.White)
                Switch(checked = audioDefault, onCheckedChange = onAudioChanged)
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Text("记录会话统计日志", color = Color.White)
                Switch(checked = loggingEnabled, onCheckedChange = onLoggingChanged)
            }
        }
    }
}

@Composable
private fun ViewerScreen(
    session: RemoteClientSession,
    initialConfig: StreamConfig,
    onConnected: (hostName: String, resolution: String?, issuedToken: String?) -> Unit,
    onDisconnect: (String?) -> Unit,
) {
    val st by session.state.collectAsState()
    var cfg by remember { mutableStateOf(initialConfig) }
    var showHud by remember { mutableStateOf(true) }
    var showKeyboardInput by remember { mutableStateOf(false) }
    var typedText by remember { mutableStateOf("") }
    var isFullscreen by remember { mutableStateOf(true) }
    var recorded by remember { mutableStateOf(false) }
    var qualityFloat by remember { mutableFloatStateOf(initialConfig.jpegQuality.toFloat()) }

    val context = LocalContext.current
    DisposableEffect(isFullscreen) {
        val window = (context as? Activity)?.window
        if (window != null) {
            val ctrl = WindowCompat.getInsetsController(window, window.decorView)
            ctrl.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            if (isFullscreen) {
                ctrl.hide(WindowInsetsCompat.Type.systemBars())
            } else {
                ctrl.show(WindowInsetsCompat.Type.systemBars())
            }
        }
        onDispose {
            val w = (context as? Activity)?.window
            if (w != null) {
                WindowCompat.getInsetsController(w, w.decorView).show(WindowInsetsCompat.Type.systemBars())
            }
        }
    }

    LaunchedEffect(st.phase, st.captureWidth) {
        if (st.phase == ConnectionPhase.Connected && !recorded) {
            val res = if (st.captureWidth > 0) "${st.captureWidth}x${st.captureHeight}" else null
            onConnected(st.hostName, res, st.issuedTrustToken)
            recorded = true
        } else if (st.phase == ConnectionPhase.Disconnected) {
            onDisconnect(st.error)
        }
    }

    var drawLeft by remember { mutableFloatStateOf(0f) }
    var drawTop by remember { mutableFloatStateOf(0f) }
    var drawW by remember { mutableFloatStateOf(1f) }
    var drawH by remember { mutableFloatStateOf(1f) }

    fun toNormalized(x: Float, y: Float): Pair<Float, Float> {
        val nx = ((x - drawLeft) / drawW.coerceAtLeast(1f)).coerceIn(0f, 1f)
        val ny = ((y - drawTop) / drawH.coerceAtLeast(1f)).coerceIn(0f, 1f)
        return nx to ny
    }

    Box(modifier = Modifier.fillMaxSize().background(Color.Black)) {
        val bmp = st.frameBitmap
        if (bmp != null) {
            val imgBmp = remember(st.frameSeq) { bmp.asImageBitmap() }
            Canvas(
                modifier = Modifier
                    .fillMaxSize()
                    .pointerInput(Unit) {
                        detectTapGestures(
                            onTap = { pos ->
                                val (nx, ny) = toNormalized(pos.x, pos.y)
                                session.sendInput(InputEvent.MouseMove(nx, ny))
                                session.sendInput(InputEvent.MouseButton(MouseBtn.Left, true))
                                session.sendInput(InputEvent.MouseButton(MouseBtn.Left, false))
                            },
                            onDoubleTap = { pos ->
                                val (nx, ny) = toNormalized(pos.x, pos.y)
                                session.sendInput(InputEvent.MouseMove(nx, ny))
                                repeat(2) {
                                    session.sendInput(InputEvent.MouseButton(MouseBtn.Left, true))
                                    session.sendInput(InputEvent.MouseButton(MouseBtn.Left, false))
                                }
                            },
                            onLongPress = { pos ->
                                val (nx, ny) = toNormalized(pos.x, pos.y)
                                session.sendInput(InputEvent.MouseMove(nx, ny))
                                session.sendInput(InputEvent.MouseButton(MouseBtn.Right, true))
                                session.sendInput(InputEvent.MouseButton(MouseBtn.Right, false))
                            },
                        )
                    }
                    .pointerInput(Unit) {
                        detectDragGestures(
                            onDragStart = { pos ->
                                val (nx, ny) = toNormalized(pos.x, pos.y)
                                session.sendInput(InputEvent.MouseMove(nx, ny))
                                session.sendInput(InputEvent.MouseButton(MouseBtn.Left, true))
                            },
                            onDrag = { change, _ ->
                                val (nx, ny) = toNormalized(change.position.x, change.position.y)
                                session.sendInput(InputEvent.MouseMove(nx, ny))
                            },
                            onDragEnd = {
                                session.sendInput(InputEvent.MouseButton(MouseBtn.Left, false))
                            },
                            onDragCancel = {
                                session.sendInput(InputEvent.MouseButton(MouseBtn.Left, false))
                            },
                        )
                    },
            ) {
                val scale = min(size.width / imgBmp.width, size.height / imgBmp.height)
                val dw = imgBmp.width * scale
                val dh = imgBmp.height * scale
                val left = (size.width - dw) / 2f
                val top = (size.height - dh) / 2f
                drawLeft = left
                drawTop = top
                drawW = dw
                drawH = dh
                drawImage(
                    image = imgBmp,
                    dstOffset = IntOffset(left.roundToInt(), top.roundToInt()),
                    dstSize = IntSize(dw.roundToInt().coerceAtLeast(1), dh.roundToInt().coerceAtLeast(1)),
                )
            }
        } else {
            Column(
                modifier = Modifier.align(Alignment.Center),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                CircularProgressIndicator(color = AccentBlue)
                Spacer(Modifier.height(10.dp))
                Text(
                    if (st.phase == ConnectionPhase.Connecting) "正在连接远端主机..." else "已连接，等待画面...",
                    color = Color.White,
                )
            }
        }

        // Top HUD Overlay
        if (showHud) {
            Surface(
                color = Color(0xCC0F172A),
                shape = RoundedCornerShape(12.dp),
                modifier = Modifier.align(Alignment.TopCenter).padding(8.dp).fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            "${st.hostName.ifBlank { "远程桌面" }} · ${st.linkMode} · ${"%.0f".format(st.fps)}FPS · RTT ${st.rttMs ?: "--"}ms · Loss ${"%.1f".format(st.lossPct)}% · ↓${formatBytes(st.totalRxBytes)}",
                            color = Color.White,
                            fontSize = 11.sp,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(onClick = { showHud = false }) {
                            Icon(Icons.Default.Close, contentDescription = "隐藏工具栏", tint = Color.LightGray)
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        IconButton(onClick = {
                            val next = cfg.copy(audioEnabled = !cfg.audioEnabled)
                            cfg = next
                            session.updateConfig(next)
                        }) {
                            Icon(
                                if (cfg.audioEnabled) Icons.Default.VolumeUp else Icons.Default.VolumeOff,
                                contentDescription = "声音",
                                tint = if (cfg.audioEnabled) AccentGreen else Color.Gray,
                            )
                        }
                        IconButton(onClick = { session.setPrivacyScreen(!st.privacyScreenActive) }) {
                            Icon(
                                Icons.Default.VisibilityOff,
                                contentDescription = "防窥黑屏",
                                tint = if (st.privacyScreenActive) AccentAmber else Color.White,
                            )
                        }
                        IconButton(onClick = { session.lockRemoteWorkstation() }) {
                            Icon(Icons.Default.Lock, contentDescription = "锁定远端", tint = Color.White)
                        }
                        IconButton(onClick = { showKeyboardInput = !showKeyboardInput }) {
                            Icon(Icons.Default.Keyboard, contentDescription = "键盘", tint = Color.White)
                        }
                        IconButton(onClick = { isFullscreen = !isFullscreen }) {
                            Icon(
                                if (isFullscreen) Icons.Default.FullscreenExit else Icons.Default.Fullscreen,
                                contentDescription = "全屏",
                                tint = Color.White,
                            )
                        }
                        Spacer(Modifier.weight(1f))
                        Button(
                            onClick = { onDisconnect(null) },
                            colors = ButtonDefaults.buttonColors(containerColor = AccentRed),
                        ) {
                            Text("断开", fontSize = 12.sp)
                        }
                    }

                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("画质 ${qualityFloat.roundToInt()}", color = Color.LightGray, fontSize = 11.sp)
                        Slider(
                            value = qualityFloat,
                            onValueChange = { qualityFloat = it },
                            onValueChangeFinished = {
                                val next = cfg.copy(jpegQuality = qualityFloat.roundToInt())
                                cfg = next
                                session.updateConfig(next)
                            },
                            valueRange = 20f..95f,
                            modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
                        )
                        listOf(50, 75, 100).forEach { pct ->
                            FilterChip(
                                selected = cfg.scalePercent == pct,
                                onClick = {
                                    val next = cfg.copy(scalePercent = pct)
                                    cfg = next
                                    session.updateConfig(next)
                                },
                                label = { Text("$pct%", fontSize = 10.sp) },
                            )
                        }
                    }
                }
            }
        } else {
            Button(
                onClick = { showHud = true },
                colors = ButtonDefaults.buttonColors(containerColor = Color(0xAA1E293B)),
                modifier = Modifier.align(Alignment.TopCenter).padding(6.dp),
            ) {
                Text("显示控制栏", fontSize = 11.sp)
            }
        }

        if (showKeyboardInput) {
            Surface(
                color = CardDark,
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier.align(Alignment.BottomCenter).padding(10.dp).fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        OutlinedButton(onClick = { sendVkTap(session, 0x5B) }) { Text("Win") }
                        OutlinedButton(onClick = { sendVkTap(session, 0x0D) }) { Text("Enter") }
                        OutlinedButton(onClick = { sendVkTap(session, 0x1B) }) { Text("Esc") }
                        OutlinedButton(onClick = { sendVkTap(session, 0x08) }) { Text("退格") }
                    }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        OutlinedTextField(
                            value = typedText,
                            onValueChange = { typedText = it },
                            label = { Text("输入 ASCII 文本发送到远端") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                            keyboardActions = KeyboardActions(onSend = {
                                sendAsciiString(session, typedText)
                                typedText = ""
                            }),
                            modifier = Modifier.weight(1f),
                        )
                        Spacer(Modifier.width(8.dp))
                        Button(onClick = {
                            sendAsciiString(session, typedText)
                            typedText = ""
                        }) { Text("发送") }
                    }
                }
            }
        }
    }
}

private fun sendVkTap(session: RemoteClientSession, vk: Int, shift: Boolean = false) {
    if (shift) session.sendInput(InputEvent.Key(0x10, true))
    session.sendInput(InputEvent.Key(vk, true))
    session.sendInput(InputEvent.Key(vk, false))
    if (shift) session.sendInput(InputEvent.Key(0x10, false))
}

private fun sendAsciiString(session: RemoteClientSession, text: String) {
    for (ch in text) {
        when (ch) {
            in 'a'..'z' -> sendVkTap(session, ch.uppercaseChar().code, shift = false)
            in 'A'..'Z' -> sendVkTap(session, ch.code, shift = true)
            in '0'..'9' -> sendVkTap(session, ch.code, shift = false)
            ' ' -> sendVkTap(session, 0x20)
            '\n' -> sendVkTap(session, 0x0D)
            '.' -> sendVkTap(session, 0xBE)
            ',' -> sendVkTap(session, 0xBC)
            '-' -> sendVkTap(session, 0xBD)
            '/' -> sendVkTap(session, 0xBF)
            ':' -> sendVkTap(session, 0xBA, shift = true)
            ';' -> sendVkTap(session, 0xBA)
            '=' -> sendVkTap(session, 0xBB)
            '+' -> sendVkTap(session, 0xBB, shift = true)
            '_' -> sendVkTap(session, 0xBD, shift = true)
        }
    }
}
