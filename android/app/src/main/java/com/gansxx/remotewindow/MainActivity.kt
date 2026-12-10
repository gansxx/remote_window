package com.gansxx.remotewindow

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import com.gansxx.remotewindow.data.SettingsStore
import com.gansxx.remotewindow.ui.RemoteWindowRoot

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val store = SettingsStore(applicationContext)
        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) {
                RemoteWindowRoot(store)
            }
        }
    }
}
