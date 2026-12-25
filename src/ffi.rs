//! Panic-safe C ABI exports for the native WinUI 3 desktop frontend (`remote_window.dll`).

use crate::auth::generate_access_password;
use crate::capture::init_dpi_awareness;
use crate::client::{ClientHandle, ClientState};
use crate::diagnostics;
use crate::host::{HostConfig, HostHandle};
use crate::protocol::{InputEvent, MouseBtn, StreamConfig};
use crate::session_log::{append_session_log, clear_session_logs, load_recent_logs};
use crate::settings::AppSettings;
use crate::transport::direct::discover_local_ipv4s;
use crate::transport::udp::probe_udp_host;
use crate::transport::Endpoint;
use serde::Serialize;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

struct CoreState {
    rt: tokio::runtime::Runtime,
    host: Mutex<Option<HostHandle>>,
    client: Mutex<Option<ClientHandle>>,
}

static CORE: OnceLock<CoreState> = OnceLock::new();

fn core() -> Option<&'static CoreState> {
    if CORE.get().is_none() {
        init_dpi_awareness();
        let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
            .try_init();
        if let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            let _ = CORE.set(CoreState {
                rt,
                host: Mutex::new(None),
                client: Mutex::new(None),
            });
        }
    }
    CORE.get()
}

fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() }
}

fn into_c_string(s: String) -> *mut c_char {
    let sanitized = s.replace('\0', "");
    match CString::new(sanitized) {
        Ok(cs) => cs.into_raw(),
        Err(_) => CString::new("").unwrap().into_raw(),
    }
}

#[derive(Serialize)]
struct HostStatusDto {
    running: bool,
    listening_addr: String,
    transport_proto: String,
    active_client: Option<String>,
    link_mode: Option<String>,
    capture_engine: Option<String>,
    screen_width: u32,
    screen_height: u32,
    fps: f32,
    kbps: f32,
    effective_quality: u8,
    fec_group_size: u8,
    audio_active: bool,
    audio_kbps: f32,
    privacy_screen_active: bool,
    codec_mode: String,
    dxgi_recreate_count: u64,
    gdi_fallback_count: u64,
    last_error: Option<String>,
}

#[derive(Serialize)]
struct ClientStatusDto {
    phase: String,
    error: Option<String>,
    host_name: String,
    capture_width: u32,
    capture_height: u32,
    encoded_width: u32,
    encoded_height: u32,
    link_mode: String,
    local_addr: String,
    peer_addr: String,
    protocol_label: String,
    fps: f32,
    avg_fps: f32,
    rtt_ms: Option<u64>,
    kbps: f32,
    rx_kbps: f32,
    tx_kbps: f32,
    loss_rate_pct: f32,
    effective_quality: u8,
    fec_group_size: u8,
    fec_recovered_shards: u64,
    dirty_rect_frames: u64,
    audio_active: bool,
    audio_kbps: f32,
    total_rx_bytes: u64,
    total_tx_bytes: u64,
    privacy_screen_active: bool,
    issued_trust_token: Option<String>,
    used_passwordless_token: bool,
    codec_mode: String,
    flicker_event_count: u64,
    black_frame_skipped_count: u64,
    keyframe_request_count: u64,
    keyframe_storm_count: u64,
    abandoned_frames: u64,
    decode_p95_ms: f32,
    render_max_gap_ms: u32,
    nack_sent_count: u64,
    freeze_hold_count: u64,
    clipboard_sync_count: u64,
}

#[no_mangle]
pub extern "C" fn rw_init() -> i32 {
    catch_unwind(|| if core().is_some() { 0 } else { -1 }).unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_shutdown() {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = c.client.lock().unwrap().take() {
                cli.disconnect();
            }
            if let Some(mut host) = c.host.lock().unwrap().take() {
                host.stop();
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_free_string(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(CString::from_raw(ptr));
    }));
}

#[no_mangle]
pub extern "C" fn rw_generate_password(len: u32) -> *mut c_char {
    catch_unwind(|| {
        let pw = generate_access_password((len as usize).clamp(4, 32));
        into_c_string(pw)
    })
    .unwrap_or_else(|_| into_c_string(String::new()))
}

#[no_mangle]
pub extern "C" fn rw_local_ips_json() -> *mut c_char {
    catch_unwind(|| {
        let ips = discover_local_ipv4s();
        let json = serde_json::to_string(&ips).unwrap_or_else(|_| "[]".into());
        into_c_string(json)
    })
    .unwrap_or_else(|_| into_c_string("[]".into()))
}

#[no_mangle]
pub extern "C" fn rw_settings_get_json() -> *mut c_char {
    catch_unwind(|| {
        let settings = AppSettings::load();
        let json = serde_json::to_string(&settings).unwrap_or_else(|_| "{}".into());
        into_c_string(json)
    })
    .unwrap_or_else(|_| into_c_string("{}".into()))
}

#[no_mangle]
pub extern "C" fn rw_settings_save_json(json_ptr: *const c_char) -> i32 {
    catch_unwind(|| {
        let raw = cstr_to_string(json_ptr);
        let Ok(settings) = serde_json::from_str::<AppSettings>(&raw) else {
            return -1;
        };
        if settings.save().is_ok() {
            0
        } else {
            -2
        }
    })
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_device_record_connected(
    name_ptr: *const c_char,
    addr_ptr: *const c_char,
    res_ptr: *const c_char,
    pw_ptr: *const c_char,
    token_ptr: *const c_char,
) -> i32 {
    catch_unwind(|| {
        let name = cstr_to_string(name_ptr);
        let addr = cstr_to_string(addr_ptr);
        let res = cstr_to_string(res_ptr);
        let pw = cstr_to_string(pw_ptr);
        let tok = cstr_to_string(token_ptr);
        let mut settings = AppSettings::load();
        settings.upsert_recent_device(
            &name,
            &addr,
            if res.trim().is_empty() {
                None
            } else {
                Some(res)
            },
            if pw.is_empty() { None } else { Some(pw) },
            if tok.trim().is_empty() {
                None
            } else {
                Some(tok)
            },
        );
        if settings.save().is_ok() {
            0
        } else {
            -1
        }
    })
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_logs_get_json(max: u32) -> *mut c_char {
    catch_unwind(|| {
        let entries = load_recent_logs((max as usize).clamp(1, 500));
        let json = serde_json::to_string(&entries).unwrap_or_else(|_| "[]".into());
        into_c_string(json)
    })
    .unwrap_or_else(|_| into_c_string("[]".into()))
}

#[no_mangle]
pub extern "C" fn rw_logs_clear() -> i32 {
    catch_unwind(|| if clear_session_logs().is_ok() { 0 } else { -1 }).unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_diagnostics_get_json(max: u32) -> *mut c_char {
    catch_unwind(|| {
        let events = diagnostics::recent_events((max as usize).clamp(1, 300));
        let json = serde_json::to_string(&events).unwrap_or_else(|_| "[]".into());
        into_c_string(json)
    })
    .unwrap_or_else(|_| into_c_string("[]".into()))
}

#[no_mangle]
pub extern "C" fn rw_diagnostics_log_path() -> *mut c_char {
    catch_unwind(|| into_c_string(diagnostics::diagnostics_file_path().to_string_lossy().into_owned()))
        .unwrap_or_else(|_| into_c_string(String::new()))
}

#[no_mangle]
pub extern "C" fn rw_diagnostics_clear() -> i32 {
    catch_unwind(|| if diagnostics::clear_events().is_ok() { 0 } else { -1 }).unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_app_version() -> *mut c_char {
    catch_unwind(|| into_c_string(env!("CARGO_PKG_VERSION").to_string()))
        .unwrap_or_else(|_| into_c_string("0.1.0".into()))
}

/// Probes a remote UDP host (`ip:port`). Returns RTT in milliseconds, or `-1` if offline.
#[no_mangle]
pub extern "C" fn rw_probe_udp(addr_ptr: *const c_char, timeout_ms: u32) -> i64 {
    catch_unwind(|| {
        let Some(c) = core() else {
            return -1;
        };
        let addr = cstr_to_string(addr_ptr);
        let timeout = Duration::from_millis((timeout_ms as u64).clamp(200, 5000));
        match c.rt.block_on(probe_udp_host(&addr, timeout)) {
            Some(ms) => ms as i64,
            None => -1,
        }
    })
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_host_start(port: u16, password_ptr: *const c_char) -> i32 {
    catch_unwind(|| {
        let Some(c) = core() else {
            return -1;
        };
        let pw = cstr_to_string(password_ptr);
        if pw.trim().is_empty() || port == 0 {
            return -2;
        }
        let mut guard = c.host.lock().unwrap();
        if let Some(mut prev) = guard.take() {
            prev.stop();
        }
        *guard = Some(HostHandle::start(HostConfig::lan(port, pw), c.rt.handle()));
        0
    })
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_host_stop() {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(mut h) = c.host.lock().unwrap().take() {
                h.stop();
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_host_status_json() -> *mut c_char {
    catch_unwind(|| {
        let dto = if let Some(c) = core() {
            if let Some(h) = &*c.host.lock().unwrap() {
                let st = h.status();
                HostStatusDto {
                    running: st.running,
                    listening_addr: st.listening_addr,
                    transport_proto: st.transport_proto,
                    active_client: st.active_client,
                    link_mode: st.link_info.map(|l| l.mode_label),
                    capture_engine: st.capture_engine.map(|e| e.to_string()),
                    screen_width: st.screen_size.0,
                    screen_height: st.screen_size.1,
                    fps: st.fps,
                    kbps: st.kbps,
                    effective_quality: st.effective_quality,
                    fec_group_size: st.fec_group_size,
                    audio_active: st.audio_active,
                    audio_kbps: st.audio_kbps,
                    privacy_screen_active: st.privacy_screen_active,
                    codec_mode: st.codec_mode,
                    dxgi_recreate_count: st.dxgi_recreate_count,
                    gdi_fallback_count: st.gdi_fallback_count,
                    last_error: st.last_error,
                }
            } else {
                HostStatusDto {
                    running: false,
                    listening_addr: String::new(),
                    transport_proto: String::new(),
                    active_client: None,
                    link_mode: None,
                    capture_engine: None,
                    screen_width: 0,
                    screen_height: 0,
                    fps: 0.0,
                    kbps: 0.0,
                    effective_quality: 0,
                    fec_group_size: 0,
                    audio_active: false,
                    audio_kbps: 0.0,
                    privacy_screen_active: false,
                    codec_mode: String::new(),
                    dxgi_recreate_count: 0,
                    gdi_fallback_count: 0,
                    last_error: None,
                }
            }
        } else {
            return into_c_string("{}".into());
        };
        let json = serde_json::to_string(&dto).unwrap_or_else(|_| "{}".into());
        into_c_string(json)
    })
    .unwrap_or_else(|_| into_c_string("{}".into()))
}

#[no_mangle]
pub extern "C" fn rw_client_connect(
    addr_ptr: *const c_char,
    password_ptr: *const c_char,
    trust_token_ptr: *const c_char,
    client_id_ptr: *const c_char,
    quality: u8,
    fps: u8,
    scale_percent: u8,
    audio_enabled: u8,
) -> i32 {
    rw_client_connect_ex(
        addr_ptr,
        password_ptr,
        trust_token_ptr,
        client_id_ptr,
        quality,
        fps,
        scale_percent,
        audio_enabled,
        0, // UDP default
        1, // clipboard sync enabled
    )
}

#[no_mangle]
pub extern "C" fn rw_client_connect_ex(
    addr_ptr: *const c_char,
    password_ptr: *const c_char,
    trust_token_ptr: *const c_char,
    client_id_ptr: *const c_char,
    quality: u8,
    fps: u8,
    scale_percent: u8,
    audio_enabled: u8,
    transport_mode: u8,
    clipboard_sync: u8,
) -> i32 {
    catch_unwind(|| {
        let Some(c) = core() else {
            return -1;
        };
        let addr = cstr_to_string(addr_ptr).trim().to_string();
        if addr.is_empty() {
            return -2;
        }
        let pw = cstr_to_string(password_ptr);
        let tok_raw = cstr_to_string(trust_token_ptr);
        let tok = if tok_raw.trim().is_empty() {
            None
        } else {
            Some(tok_raw)
        };
        let mut cid = cstr_to_string(client_id_ptr);
        if cid.trim().is_empty() {
            cid = AppSettings::load().client_id;
        }
        let cfg = StreamConfig {
            jpeg_quality: quality,
            target_fps: fps,
            scale_percent,
            audio_enabled: audio_enabled != 0,
        }
        .sanitized();
        let client_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Flutter-Client".into());
        let endpoint = if transport_mode == 1 {
            Endpoint::DirectTcp { addr }
        } else {
            Endpoint::DirectUdp { addr }
        };

        let mut guard = c.client.lock().unwrap();
        if let Some(old) = guard.take() {
            old.disconnect();
        }
        let handle = ClientHandle::connect_ex(
            endpoint,
            pw,
            tok,
            cid,
            client_name,
            cfg,
            true,
            None,
            c.rt.handle(),
        );
        handle.set_clipboard_sync_enabled(clipboard_sync != 0);
        *guard = Some(handle);
        0
    })
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_client_send_clipboard(text_ptr: *const c_char) {
    let _ = catch_unwind(|| {
        let text = cstr_to_string(text_ptr);
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.send_clipboard_text(text);
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_set_clipboard_sync(enabled: u8) {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.set_clipboard_sync_enabled(enabled != 0);
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_disconnect() {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = c.client.lock().unwrap().take() {
                cli.disconnect();
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_save_session_log(peer_addr_ptr: *const c_char, enabled: u8) -> i32 {
    catch_unwind(|| {
        if enabled == 0 {
            return 0;
        }
        let Some(c) = CORE.get() else {
            return -1;
        };
        let peer_addr = cstr_to_string(peer_addr_ptr);
        let guard = c.client.lock().unwrap();
        let Some(cli) = &*guard else {
            return 0;
        };
        let entry = cli.build_session_log_entry(&peer_addr);
        if entry.total_rx_bytes == 0 && entry.total_tx_bytes == 0 {
            return 0;
        }
        if append_session_log(&entry).is_ok() {
            0
        } else {
            -1
        }
    })
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_client_status_json() -> *mut c_char {
    catch_unwind(|| {
        let Some(c) = core() else {
            return into_c_string("{}".into());
        };
        let guard = c.client.lock().unwrap();
        let dto = if let Some(cli) = &*guard {
            let (phase, error) = match cli.state() {
                ClientState::Connecting => ("Connecting".to_string(), None),
                ClientState::Connected => ("Connected".to_string(), None),
                ClientState::Disconnected(err) => ("Disconnected".to_string(), err),
            };
            let st = cli.stats();
            ClientStatusDto {
                phase,
                error,
                host_name: st.host_name,
                capture_width: st.capture_width,
                capture_height: st.capture_height,
                encoded_width: st.encoded_width,
                encoded_height: st.encoded_height,
                link_mode: st.link_info.mode_label,
                local_addr: st.link_info.local_addr,
                peer_addr: st.link_info.peer_addr,
                protocol_label: st.protocol_label,
                fps: st.fps,
                avg_fps: st.avg_fps,
                rtt_ms: st.rtt_ms,
                kbps: st.kbps,
                rx_kbps: st.rx_kbps,
                tx_kbps: st.tx_kbps,
                loss_rate_pct: st.loss_rate_pct,
                effective_quality: st.effective_quality,
                fec_group_size: st.fec_group_size,
                fec_recovered_shards: st.fec_recovered_shards,
                dirty_rect_frames: st.dirty_rect_frames,
                audio_active: st.audio_active,
                audio_kbps: st.audio_kbps,
                total_rx_bytes: st.total_rx_bytes,
                total_tx_bytes: st.total_tx_bytes,
                privacy_screen_active: st.privacy_screen_active,
                issued_trust_token: st.issued_trust_token,
                used_passwordless_token: st.used_passwordless_token,
                codec_mode: st.codec_mode,
                flicker_event_count: st.flicker_event_count,
                black_frame_skipped_count: st.black_frame_skipped_count,
                keyframe_request_count: st.keyframe_request_count,
                keyframe_storm_count: st.keyframe_storm_count,
                abandoned_frames: st.abandoned_frames,
                decode_p95_ms: st.decode_p95_ms,
                render_max_gap_ms: st.render_max_gap_ms,
                nack_sent_count: st.nack_sent_count,
                freeze_hold_count: st.freeze_hold_count,
                clipboard_sync_count: st.clipboard_sync_count,
            }
        } else {
            ClientStatusDto {
                phase: "Idle".to_string(),
                error: None,
                host_name: String::new(),
                capture_width: 0,
                capture_height: 0,
                encoded_width: 0,
                encoded_height: 0,
                link_mode: String::new(),
                local_addr: String::new(),
                peer_addr: String::new(),
                protocol_label: "UDP v4".to_string(),
                fps: 0.0,
                avg_fps: 0.0,
                rtt_ms: None,
                kbps: 0.0,
                rx_kbps: 0.0,
                tx_kbps: 0.0,
                loss_rate_pct: 0.0,
                effective_quality: 0,
                fec_group_size: 0,
                fec_recovered_shards: 0,
                dirty_rect_frames: 0,
                audio_active: false,
                audio_kbps: 0.0,
                total_rx_bytes: 0,
                total_tx_bytes: 0,
                privacy_screen_active: false,
                issued_trust_token: None,
                used_passwordless_token: false,
                codec_mode: String::new(),
                flicker_event_count: 0,
                black_frame_skipped_count: 0,
                keyframe_request_count: 0,
                keyframe_storm_count: 0,
                abandoned_frames: 0,
                decode_p95_ms: 0.0,
                render_max_gap_ms: 0,
                nack_sent_count: 0,
                freeze_hold_count: 0,
                clipboard_sync_count: 0,
            }
        };
        let json = serde_json::to_string(&dto).unwrap_or_else(|_| "{}".into());
        into_c_string(json)
    })
    .unwrap_or_else(|_| into_c_string("{}".into()))
}

#[no_mangle]
pub extern "C" fn rw_client_poll_frame_bgra(
    last_seq: u64,
    out_buf: *mut u8,
    buf_cap: u32,
    out_seq: *mut u64,
    out_w: *mut u32,
    out_h: *mut u32,
    out_cap_w: *mut u32,
    out_cap_h: *mut u32,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(c) = CORE.get() else {
            return -1;
        };
        let guard = c.client.lock().unwrap();
        let Some(cli) = &*guard else {
            return 0;
        };
        let Some(frame) = cli.latest_frame_if_newer(last_seq) else {
            return 0;
        };
        unsafe {
            if !out_w.is_null() {
                *out_w = frame.width;
            }
            if !out_h.is_null() {
                *out_h = frame.height;
            }
            if !out_cap_w.is_null() {
                *out_cap_w = frame.capture_width;
            }
            if !out_cap_h.is_null() {
                *out_cap_h = frame.capture_height;
            }
            if !out_seq.is_null() {
                *out_seq = frame.seq;
            }
        }
        let needed = frame.rgba.len();
        if out_buf.is_null() || (buf_cap as usize) < needed {
            return -2;
        }
        unsafe {
            let dst = std::slice::from_raw_parts_mut(out_buf, needed);
            frame.copy_to_bgra(dst);
        }
        1
    }))
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_client_poll_frame_rgba(
    last_seq: u64,
    out_buf: *mut u8,
    buf_cap: u32,
    out_seq: *mut u64,
    out_w: *mut u32,
    out_h: *mut u32,
    out_cap_w: *mut u32,
    out_cap_h: *mut u32,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(c) = CORE.get() else {
            return -1;
        };
        let guard = c.client.lock().unwrap();
        let Some(cli) = &*guard else {
            return 0;
        };
        let Some(frame) = cli.latest_frame_if_newer(last_seq) else {
            return 0;
        };
        unsafe {
            if !out_w.is_null() {
                *out_w = frame.width;
            }
            if !out_h.is_null() {
                *out_h = frame.height;
            }
            if !out_cap_w.is_null() {
                *out_cap_w = frame.capture_width;
            }
            if !out_cap_h.is_null() {
                *out_cap_h = frame.capture_height;
            }
            if !out_seq.is_null() {
                *out_seq = frame.seq;
            }
        }
        let needed = frame.rgba.len();
        if out_buf.is_null() || (buf_cap as usize) < needed {
            return -2;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(frame.rgba.as_ptr(), out_buf, needed);
        }
        1
    }))
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn rw_client_update_config(
    quality: u8,
    fps: u8,
    scale_percent: u8,
    audio_enabled: u8,
) {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.update_config(StreamConfig {
                    jpeg_quality: quality,
                    target_fps: fps,
                    scale_percent,
                    audio_enabled: audio_enabled != 0,
                });
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_set_privacy_screen(enabled: u8) {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.set_privacy_screen(enabled != 0);
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_lock_workstation() {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.lock_remote_workstation();
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_request_keyframe() {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.request_keyframe();
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_send_mouse_abs(x: f32, y: f32) {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.send_input(InputEvent::MouseMove { x, y });
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_send_mouse_rel(dx: i32, dy: i32) {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.send_input(InputEvent::MouseMoveRel { dx, dy });
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_send_mouse_btn(button: u8, pressed: u8) {
    let _ = catch_unwind(|| {
        if let Some(btn) = MouseBtn::from_wire(button) {
            if let Some(c) = CORE.get() {
                if let Some(cli) = &*c.client.lock().unwrap() {
                    cli.send_input(InputEvent::MouseButton {
                        button: btn,
                        pressed: pressed != 0,
                    });
                }
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_send_mouse_wheel(delta_x: f32, delta_y: f32) {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.send_input(InputEvent::MouseWheel { delta_x, delta_y });
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_send_key(vk: u16, pressed: u8) {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.send_input(InputEvent::Key {
                    vk,
                    pressed: pressed != 0,
                });
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn rw_client_release_all_keys() {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            if let Some(cli) = &*c.client.lock().unwrap() {
                cli.send_input(InputEvent::ReleaseAllKeys);
            }
        }
    });
}
