package com.gansxx.remote_window_app

import com.gansxx.remotewindow.RemoteSessionPlugin
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine

class MainActivity : FlutterActivity() {
    private var plugin: RemoteSessionPlugin? = null

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        plugin = RemoteSessionPlugin(this, flutterEngine)
    }

    override fun onDestroy() {
        plugin?.dispose()
        plugin = null
        super.onDestroy()
    }
}
