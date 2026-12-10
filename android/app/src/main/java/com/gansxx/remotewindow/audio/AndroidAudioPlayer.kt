package com.gansxx.remotewindow.audio

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack

class AndroidAudioPlayer(initialMuted: Boolean) {
    @Volatile
    private var muted: Boolean = initialMuted
    private var track: AudioTrack? = null
    private var currentSampleRate: Int = 0

    fun setMuted(muted: Boolean) {
        this.muted = muted
    }

    @Synchronized
    fun writePcm(sampleRate: Int, channels: Int, pcmI16Le: ByteArray) {
        if (muted || pcmI16Le.isEmpty()) return
        try {
            if (track == null || currentSampleRate != sampleRate) {
                release()
                val channelMask = if (channels <= 1) {
                    AudioFormat.CHANNEL_OUT_MONO
                } else {
                    AudioFormat.CHANNEL_OUT_STEREO
                }
                val minBuf = AudioTrack.getMinBufferSize(
                    sampleRate,
                    channelMask,
                    AudioFormat.ENCODING_PCM_16BIT,
                ).coerceAtLeast(4096)

                val built = AudioTrack.Builder()
                    .setAudioAttributes(
                        AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                            .build(),
                    )
                    .setAudioFormat(
                        AudioFormat.Builder()
                            .setSampleRate(sampleRate)
                            .setChannelMask(channelMask)
                            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                            .build(),
                    )
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .setBufferSizeInBytes(minBuf * 2)
                    .build()
                built.play()
                track = built
                currentSampleRate = sampleRate
            }
            track?.write(pcmI16Le, 0, pcmI16Le.size, AudioTrack.WRITE_NON_BLOCKING)
        } catch (_: Throwable) {
            release()
        }
    }

    @Synchronized
    fun release() {
        try {
            track?.pause()
            track?.flush()
            track?.release()
        } catch (_: Throwable) {
        }
        track = null
        currentSampleRate = 0
    }
}
