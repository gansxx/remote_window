package com.gansxx.remotewindow.data

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

data class DeviceEntry(
    val id: String,
    val name: String,
    val addr: String,
    val savedPassword: String? = null,
    val trustToken: String? = null,
    val note: String = "",
    val lastResolution: String? = null,
) {
    val isPasswordless: Boolean
        get() = !trustToken.isNullOrBlank() || !savedPassword.isNullOrBlank()
}

data class SessionLogEntry(
    val hostName: String,
    val peerAddr: String,
    val linkMode: String,
    val durationSecs: Float,
    val avgFps: Float,
    val avgLossPct: Float,
    val avgRxKbps: Float,
    val avgTxKbps: Float,
    val totalRxBytes: Long,
    val totalTxBytes: Long,
    val avgRttMs: Float?,
)

class SettingsStore(context: Context) {
    private val prefs = context.getSharedPreferences("remote_window_prefs", Context.MODE_PRIVATE)

    fun getOrCreateClientId(): String {
        val existing = prefs.getString("client_id", null)
        if (!existing.isNullOrBlank()) return existing
        val created = "android-" + UUID.randomUUID().toString().replace("-", "").take(16)
        prefs.edit().putString("client_id", created).apply()
        return created
    }

    fun isAudioEnabled(): Boolean = prefs.getBoolean("audio_enabled", true)
    fun setAudioEnabled(enabled: Boolean) {
        prefs.edit().putBoolean("audio_enabled", enabled).apply()
    }

    fun isSessionLoggingEnabled(): Boolean = prefs.getBoolean("session_logging_enabled", true)
    fun setSessionLoggingEnabled(enabled: Boolean) {
        prefs.edit().putBoolean("session_logging_enabled", enabled).apply()
    }

    fun getLastAddr(): String = prefs.getString("last_addr", "192.168.31.2:33990") ?: "192.168.31.2:33990"
    fun setLastAddr(addr: String) {
        prefs.edit().putString("last_addr", addr).apply()
    }

    fun loadDevices(): List<DeviceEntry> {
        val raw = prefs.getString("devices_json", "[]") ?: "[]"
        return try {
            val arr = JSONArray(raw)
            (0 until arr.length()).map { idx ->
                val o = arr.getJSONObject(idx)
                DeviceEntry(
                    id = o.optString("id", "dev-$idx"),
                    name = o.optString("name", o.optString("addr")),
                    addr = o.optString("addr"),
                    savedPassword = o.optString("savedPassword").takeIf { it.isNotBlank() },
                    trustToken = o.optString("trustToken").takeIf { it.isNotBlank() },
                    note = o.optString("note", ""),
                    lastResolution = o.optString("lastResolution").takeIf { it.isNotBlank() },
                )
            }
        } catch (_: Exception) {
            emptyList()
        }
    }

    fun saveDevices(devices: List<DeviceEntry>) {
        val arr = JSONArray()
        for (d in devices) {
            val o = JSONObject()
            o.put("id", d.id)
            o.put("name", d.name)
            o.put("addr", d.addr)
            if (!d.savedPassword.isNullOrBlank()) o.put("savedPassword", d.savedPassword)
            if (!d.trustToken.isNullOrBlank()) o.put("trustToken", d.trustToken)
            o.put("note", d.note)
            if (!d.lastResolution.isNullOrBlank()) o.put("lastResolution", d.lastResolution)
            arr.put(o)
        }
        prefs.edit().putString("devices_json", arr.toString()).apply()
    }

    fun upsertRecentDevice(
        name: String,
        addr: String,
        resolution: String?,
        password: String?,
        trustToken: String?,
    ) {
        val cleanAddr = addr.trim()
        if (cleanAddr.isEmpty()) return
        val list = loadDevices().toMutableList()
        val idx = list.indexOfFirst { it.addr.equals(cleanAddr, ignoreCase = true) }
        if (idx >= 0) {
            val old = list[idx]
            list[idx] = old.copy(
                name = name.ifBlank { old.name },
                savedPassword = password?.takeIf { it.isNotBlank() } ?: old.savedPassword,
                trustToken = trustToken?.takeIf { it.isNotBlank() } ?: old.trustToken,
                lastResolution = resolution ?: old.lastResolution,
            )
        } else {
            list.add(
                0,
                DeviceEntry(
                    id = "dev-${System.currentTimeMillis()}",
                    name = name.ifBlank { cleanAddr },
                    addr = cleanAddr,
                    savedPassword = password?.takeIf { it.isNotBlank() },
                    trustToken = trustToken?.takeIf { it.isNotBlank() },
                    lastResolution = resolution,
                ),
            )
        }
        saveDevices(list)
    }

    fun loadLogs(): List<SessionLogEntry> {
        val raw = prefs.getString("session_logs_json", "[]") ?: "[]"
        return try {
            val arr = JSONArray(raw)
            (0 until arr.length()).map { idx ->
                val o = arr.getJSONObject(idx)
                SessionLogEntry(
                    hostName = o.optString("hostName", "--"),
                    peerAddr = o.optString("peerAddr", "--"),
                    linkMode = o.optString("linkMode", "--"),
                    durationSecs = o.optDouble("durationSecs", 0.0).toFloat(),
                    avgFps = o.optDouble("avgFps", 0.0).toFloat(),
                    avgLossPct = o.optDouble("avgLossPct", 0.0).toFloat(),
                    avgRxKbps = o.optDouble("avgRxKbps", 0.0).toFloat(),
                    avgTxKbps = o.optDouble("avgTxKbps", 0.0).toFloat(),
                    totalRxBytes = o.optLong("totalRxBytes", 0L),
                    totalTxBytes = o.optLong("totalTxBytes", 0L),
                    avgRttMs = if (o.has("avgRttMs") && !o.isNull("avgRttMs")) {
                        o.getDouble("avgRttMs").toFloat()
                    } else {
                        null
                    },
                )
            }
        } catch (_: Exception) {
            emptyList()
        }
    }

    fun appendLog(entry: SessionLogEntry) {
        if (!isSessionLoggingEnabled()) return
        val existing = loadLogs().toMutableList()
        existing.add(0, entry)
        if (existing.size > 100) {
            existing.subList(100, existing.size).clear()
        }
        val arr = JSONArray()
        for (e in existing) {
            val o = JSONObject()
            o.put("hostName", e.hostName)
            o.put("peerAddr", e.peerAddr)
            o.put("linkMode", e.linkMode)
            o.put("durationSecs", e.durationSecs.toDouble())
            o.put("avgFps", e.avgFps.toDouble())
            o.put("avgLossPct", e.avgLossPct.toDouble())
            o.put("avgRxKbps", e.avgRxKbps.toDouble())
            o.put("avgTxKbps", e.avgTxKbps.toDouble())
            o.put("totalRxBytes", e.totalRxBytes)
            o.put("totalTxBytes", e.totalTxBytes)
            if (e.avgRttMs != null) o.put("avgRttMs", e.avgRttMs.toDouble())
            arr.put(o)
        }
        prefs.edit().putString("session_logs_json", arr.toString()).apply()
    }

    fun clearLogs() {
        prefs.edit().putString("session_logs_json", "[]").apply()
    }
}

fun formatBytes(bytes: Long): String {
    val b = bytes.toDouble()
    return when {
        b >= 1024.0 * 1024.0 * 1024.0 -> String.format("%.2f GB", b / (1024.0 * 1024.0 * 1024.0))
        b >= 1024.0 * 1024.0 -> String.format("%.2f MB", b / (1024.0 * 1024.0))
        b >= 1024.0 -> String.format("%.1f KB", b / 1024.0)
        else -> "$bytes B"
    }
}
