using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace RemoteWindow.WinUI.Native;

public static unsafe class RustCore
{
    private const string DllName = "remote_window.dll";

    private static readonly JsonSerializerOptions JsonOpts = new()
    {
        PropertyNameCaseInsensitive = true,
    };

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern int rw_init();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_shutdown();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern void rw_free_string(IntPtr ptr);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr rw_generate_password(uint len);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr rw_local_ips_json();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr rw_settings_get_json();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Ansi)]
    private static extern int rw_settings_save_json(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string json);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Ansi)]
    public static extern int rw_device_record_connected(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string name,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string addr,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string resolution,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string password,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string trustToken);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr rw_logs_get_json(uint max);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern int rw_logs_clear();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Ansi)]
    public static extern long rw_probe_udp(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string addr,
        uint timeoutMs);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Ansi)]
    public static extern int rw_host_start(
        ushort port,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string password);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_host_stop();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr rw_host_status_json();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Ansi)]
    public static extern int rw_client_connect(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string addr,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string password,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string trustToken,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string clientId,
        byte quality,
        byte fps,
        byte scalePercent,
        byte audioEnabled);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_disconnect();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Ansi)]
    public static extern int rw_client_save_session_log(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string peerAddr,
        byte enabled);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr rw_client_status_json();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern int rw_client_poll_frame_bgra(
        ulong lastSeq,
        byte* outBuf,
        uint bufCap,
        out ulong outSeq,
        out uint outW,
        out uint outH,
        out uint outCapW,
        out uint outCapH);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_update_config(
        byte quality,
        byte fps,
        byte scalePercent,
        byte audioEnabled);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_set_privacy_screen(byte enabled);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_lock_workstation();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_request_keyframe();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_send_mouse_abs(float x, float y);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_send_mouse_rel(int dx, int dy);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_send_mouse_btn(byte button, byte pressed);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_send_mouse_wheel(float deltaX, float deltaY);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_send_key(ushort vk, byte pressed);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    public static extern void rw_client_release_all_keys();

    private static string ConsumeString(IntPtr ptr)
    {
        if (ptr == IntPtr.Zero) return string.Empty;
        try
        {
            return Marshal.PtrToStringUTF8(ptr) ?? string.Empty;
        }
        finally
        {
            rw_free_string(ptr);
        }
    }

    public static string GeneratePassword(uint len = 6) => ConsumeString(rw_generate_password(len));

    public static List<string> GetLocalIps()
    {
        var json = ConsumeString(rw_local_ips_json());
        return JsonSerializer.Deserialize<List<string>>(json, JsonOpts) ?? new();
    }

    public static AppSettingsDto GetSettings()
    {
        var json = ConsumeString(rw_settings_get_json());
        return JsonSerializer.Deserialize<AppSettingsDto>(json, JsonOpts) ?? new();
    }

    public static bool SaveSettings(AppSettingsDto settings)
    {
        var json = JsonSerializer.Serialize(settings, JsonOpts);
        return rw_settings_save_json(json) == 0;
    }

    public static List<SessionLogEntryDto> GetLogs(uint max = 100)
    {
        var json = ConsumeString(rw_logs_get_json(max));
        return JsonSerializer.Deserialize<List<SessionLogEntryDto>>(json, JsonOpts) ?? new();
    }

    public static HostStatusDto GetHostStatus()
    {
        var json = ConsumeString(rw_host_status_json());
        return JsonSerializer.Deserialize<HostStatusDto>(json, JsonOpts) ?? new();
    }

    public static ClientStatusDto GetClientStatus()
    {
        var json = ConsumeString(rw_client_status_json());
        return JsonSerializer.Deserialize<ClientStatusDto>(json, JsonOpts) ?? new();
    }

    public static string FormatBytes(ulong bytes)
    {
        const double kb = 1024.0;
        const double mb = kb * 1024.0;
        const double gb = mb * 1024.0;
        if (bytes >= gb) return $"{bytes / gb:F2} GB";
        if (bytes >= mb) return $"{bytes / mb:F2} MB";
        if (bytes >= kb) return $"{bytes / kb:F1} KB";
        return $"{bytes} B";
    }
}

public sealed class DeviceEntryDto
{
    [JsonPropertyName("id")] public string Id { get; set; } = "";
    [JsonPropertyName("name")] public string Name { get; set; } = "";
    [JsonPropertyName("addr")] public string Addr { get; set; } = "";
    [JsonPropertyName("transport_mode")] public string TransportMode { get; set; } = "局域网直连 (UDP)";
    [JsonPropertyName("saved_password")] public string? SavedPassword { get; set; }
    [JsonPropertyName("trust_token")] public string? TrustToken { get; set; }
    [JsonPropertyName("note")] public string Note { get; set; } = "";
    [JsonPropertyName("last_connected")] public string? LastConnected { get; set; }
    [JsonPropertyName("last_resolution")] public string? LastResolution { get; set; }
}

public sealed class TrustedClientDto
{
    [JsonPropertyName("client_id")] public string ClientId { get; set; } = "";
    [JsonPropertyName("client_name")] public string ClientName { get; set; } = "";
    [JsonPropertyName("token_hex")] public string TokenHex { get; set; } = "";
    [JsonPropertyName("granted_at")] public string GrantedAt { get; set; } = "";
}

public sealed class AppSettingsDto
{
    [JsonPropertyName("auto_start_host")] public bool AutoStartHost { get; set; }
    [JsonPropertyName("host_port")] public ushort HostPort { get; set; } = 33990;
    [JsonPropertyName("remember_host_password")] public bool RememberHostPassword { get; set; } = true;
    [JsonPropertyName("host_password")] public string HostPassword { get; set; } = "";
    [JsonPropertyName("audio_enabled")] public bool AudioEnabled { get; set; } = true;
    [JsonPropertyName("session_logging_enabled")] public bool SessionLoggingEnabled { get; set; } = true;
    [JsonPropertyName("minimize_to_tray_on_close")] public bool MinimizeToTrayOnClose { get; set; } = true;
    [JsonPropertyName("client_id")] public string ClientId { get; set; } = "";
    [JsonPropertyName("devices")] public List<DeviceEntryDto> Devices { get; set; } = new();
    [JsonPropertyName("trusted_clients")] public List<TrustedClientDto> TrustedClients { get; set; } = new();
}

public sealed class SessionLogEntryDto
{
    [JsonPropertyName("started_at")] public string StartedAt { get; set; } = "";
    [JsonPropertyName("ended_at")] public string EndedAt { get; set; } = "";
    [JsonPropertyName("duration_secs")] public float DurationSecs { get; set; }
    [JsonPropertyName("host_name")] public string HostName { get; set; } = "";
    [JsonPropertyName("peer_addr")] public string PeerAddr { get; set; } = "";
    [JsonPropertyName("link_mode")] public string LinkMode { get; set; } = "";
    [JsonPropertyName("avg_fps")] public float AvgFps { get; set; }
    [JsonPropertyName("avg_loss_pct")] public float AvgLossPct { get; set; }
    [JsonPropertyName("avg_rx_kbps")] public float AvgRxKbps { get; set; }
    [JsonPropertyName("avg_tx_kbps")] public float AvgTxKbps { get; set; }
    [JsonPropertyName("total_rx_bytes")] public ulong TotalRxBytes { get; set; }
    [JsonPropertyName("total_tx_bytes")] public ulong TotalTxBytes { get; set; }
    [JsonPropertyName("avg_rtt_ms")] public float? AvgRttMs { get; set; }
}

public sealed class HostStatusDto
{
    [JsonPropertyName("running")] public bool Running { get; set; }
    [JsonPropertyName("listening_addr")] public string ListeningAddr { get; set; } = "";
    [JsonPropertyName("active_client")] public string? ActiveClient { get; set; }
    [JsonPropertyName("link_mode")] public string? LinkMode { get; set; }
    [JsonPropertyName("capture_engine")] public string? CaptureEngine { get; set; }
    [JsonPropertyName("screen_width")] public uint ScreenWidth { get; set; }
    [JsonPropertyName("screen_height")] public uint ScreenHeight { get; set; }
    [JsonPropertyName("fps")] public float Fps { get; set; }
    [JsonPropertyName("kbps")] public float Kbps { get; set; }
    [JsonPropertyName("effective_quality")] public byte EffectiveQuality { get; set; }
    [JsonPropertyName("fec_group_size")] public byte FecGroupSize { get; set; }
    [JsonPropertyName("audio_active")] public bool AudioActive { get; set; }
    [JsonPropertyName("audio_kbps")] public float AudioKbps { get; set; }
    [JsonPropertyName("privacy_screen_active")] public bool PrivacyScreenActive { get; set; }
    [JsonPropertyName("last_error")] public string? LastError { get; set; }
}

public sealed class ClientStatusDto
{
    [JsonPropertyName("phase")] public string Phase { get; set; } = "Idle";
    [JsonPropertyName("error")] public string? Error { get; set; }
    [JsonPropertyName("host_name")] public string HostName { get; set; } = "";
    [JsonPropertyName("capture_width")] public uint CaptureWidth { get; set; }
    [JsonPropertyName("capture_height")] public uint CaptureHeight { get; set; }
    [JsonPropertyName("encoded_width")] public uint EncodedWidth { get; set; }
    [JsonPropertyName("encoded_height")] public uint EncodedHeight { get; set; }
    [JsonPropertyName("link_mode")] public string LinkMode { get; set; } = "";
    [JsonPropertyName("local_addr")] public string LocalAddr { get; set; } = "";
    [JsonPropertyName("peer_addr")] public string PeerAddr { get; set; } = "";
    [JsonPropertyName("protocol_label")] public string ProtocolLabel { get; set; } = "UDP v4";
    [JsonPropertyName("fps")] public float Fps { get; set; }
    [JsonPropertyName("avg_fps")] public float AvgFps { get; set; }
    [JsonPropertyName("rtt_ms")] public ulong? RttMs { get; set; }
    [JsonPropertyName("kbps")] public float Kbps { get; set; }
    [JsonPropertyName("rx_kbps")] public float RxKbps { get; set; }
    [JsonPropertyName("tx_kbps")] public float TxKbps { get; set; }
    [JsonPropertyName("loss_rate_pct")] public float LossRatePct { get; set; }
    [JsonPropertyName("effective_quality")] public byte EffectiveQuality { get; set; }
    [JsonPropertyName("fec_group_size")] public byte FecGroupSize { get; set; }
    [JsonPropertyName("fec_recovered_shards")] public ulong FecRecoveredShards { get; set; }
    [JsonPropertyName("dirty_rect_frames")] public ulong DirtyRectFrames { get; set; }
    [JsonPropertyName("audio_active")] public bool AudioActive { get; set; }
    [JsonPropertyName("audio_kbps")] public float AudioKbps { get; set; }
    [JsonPropertyName("total_rx_bytes")] public ulong TotalRxBytes { get; set; }
    [JsonPropertyName("total_tx_bytes")] public ulong TotalTxBytes { get; set; }
    [JsonPropertyName("privacy_screen_active")] public bool PrivacyScreenActive { get; set; }
    [JsonPropertyName("issued_trust_token")] public string? IssuedTrustToken { get; set; }
    [JsonPropertyName("used_passwordless_token")] public bool UsedPasswordlessToken { get; set; }
}
