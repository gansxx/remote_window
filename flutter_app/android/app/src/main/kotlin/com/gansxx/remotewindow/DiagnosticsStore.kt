package com.gansxx.remotewindow

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.ArrayDeque

class DiagnosticsStore(context: Context) {
    private val logsDir = File(context.filesDir, "logs").apply { mkdirs() }
    val diagnosticsFile = File(logsDir, "diagnostics.jsonl")
    val sessionsFile = File(logsDir, "sessions.jsonl")
    private val maxEvents = 300
    private val maxBytes = 5L * 1024L * 1024L
    private val ring = ArrayDeque<String>(maxEvents)

    init {
        synchronized(this) {
            if (diagnosticsFile.exists()) {
                diagnosticsFile.readLines().takeLast(maxEvents).forEach { line ->
                    if (line.isNotBlank()) ring.addLast(line)
                }
            }
        }
    }

    @Synchronized
    fun recordEvent(
        category: String,
        severity: String,
        code: String,
        message: String,
        metrics: Map<String, Any?> = emptyMap(),
    ) {
        val obj = JSONObject()
        obj.put("ts_ms", System.currentTimeMillis())
        obj.put("category", category)
        obj.put("severity", severity)
        obj.put("code", code)
        obj.put("message", message)
        val mObj = JSONObject()
        for ((k, v) in metrics) {
            mObj.put(k, v ?: JSONObject.NULL)
        }
        obj.put("metrics", mObj)
        val line = obj.toString()

        if (ring.size >= maxEvents) ring.removeFirst()
        ring.addLast(line)
        appendRotated(diagnosticsFile, line)
    }

    @Synchronized
    fun appendSessionLog(jsonLine: String) {
        appendRotated(sessionsFile, jsonLine)
    }

    @Synchronized
    fun recentEventsJson(max: Int): String {
        val arr = JSONArray()
        ring.reversed().take(max.coerceIn(1, maxEvents)).forEach { line ->
            runCatching { arr.put(JSONObject(line)) }
        }
        return arr.toString()
    }

    @Synchronized
    fun recentSessionsJson(max: Int): String {
        val arr = JSONArray()
        if (sessionsFile.exists()) {
            sessionsFile.readLines().filter { it.isNotBlank() }.reversed().take(max.coerceIn(1, 200)).forEach { line ->
                runCatching { arr.put(JSONObject(line)) }
            }
        }
        return arr.toString()
    }

    @Synchronized
    fun clearDiagnostics() {
        ring.clear()
        diagnosticsFile.delete()
        File(logsDir, "diagnostics.jsonl.1").delete()
    }

    @Synchronized
    fun clearSessions() {
        sessionsFile.delete()
        File(logsDir, "sessions.jsonl.1").delete()
    }

    private fun appendRotated(file: File, line: String) {
        runCatching {
            file.parentFile?.mkdirs()
            if (file.exists() && file.length() >= maxBytes) {
                val bak = File(file.parentFile, "${file.name}.1")
                bak.delete()
                file.renameTo(bak)
            }
            file.appendText(line + "\n")
        }
    }
}
