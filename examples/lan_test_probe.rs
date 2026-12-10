use png::Encoder;
use remote_window::client::{ClientHandle, ClientState};
use remote_window::protocol::{ClientMessage, InputEvent, StreamConfig};
use remote_window::transport::Endpoint;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut addr = "192.168.31.2:33990".to_string();
    let mut password = String::new();
    let mut out_dir = PathBuf::from(".");

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--addr" if i + 1 < args.len() => {
                addr = args[i + 1].clone();
                i += 2;
            }
            "--password" if i + 1 < args.len() => {
                password = args[i + 1].clone();
                i += 2;
            }
            "--out-dir" if i + 1 < args.len() => {
                out_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            _ => i += 1,
        }
    }

    fs::create_dir_all(&out_dir)?;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    // Test 1: Wrong password rejection
    let (wrong_rejected, wrong_reason) = test_wrong_password(&addr, rt.handle());
    println!("Test 1 (Wrong Password Rejected): {wrong_rejected} | reason={wrong_reason:?}");

    // Test 2: Valid HMAC auth + 100% Q85 30fps + Audio
    let cfg_100 = StreamConfig {
        jpeg_quality: 85,
        target_fps: 30,
        scale_percent: 100,
        audio_enabled: true,
    };
    let client = ClientHandle::connect_with_options(
        Endpoint::DirectUdp { addr: addr.clone() },
        password,
        cfg_100,
        false,
        None,
        rt.handle(),
    );

    let conn_deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match client.state() {
            ClientState::Connected => break,
            ClientState::Disconnected(reason) => {
                anyhow::bail!("Client disconnected before auth completed: {reason:?}");
            }
            ClientState::Connecting => {
                if Instant::now() >= conn_deadline {
                    anyhow::bail!("Timed out connecting to {addr}");
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }

    client.send(ClientMessage::Ping {
        seq: 1001,
        timestamp_ms: 1,
    });
    let phase_100 = collect_phase(
        &client,
        Duration::from_millis(3500),
        0,
        0.40,
        &out_dir.join("01_remote_desktop_100pct_q85.png"),
    )?;
    println!(
        "Test 2 (100% Q85 30fps): frames={}, {}x{} -> {}x{}, fps={:.1}, kbps={:.1}, rtt={:?}ms",
        phase_100.frames_received,
        phase_100.capture_width,
        phase_100.capture_height,
        phase_100.encoded_width,
        phase_100.encoded_height,
        phase_100.fps,
        phase_100.kbps,
        phase_100.rtt_ms,
    );

    // Test 3: Dynamic resize 75% Q70 30fps
    client.update_config(StreamConfig {
        jpeg_quality: 70,
        target_fps: 30,
        scale_percent: 75,
        audio_enabled: true,
    });
    std::thread::sleep(Duration::from_millis(250));
    let start_seq_75 = phase_100.last_seq;
    let phase_75 = collect_phase(
        &client,
        Duration::from_millis(2500),
        start_seq_75,
        0.50,
        &out_dir.join("02_remote_desktop_75pct_q70.png"),
    )?;
    println!(
        "Test 3 (75% Q70 30fps): frames={}, {}x{} -> {}x{}, fps={:.1}, kbps={:.1}, rtt={:?}ms",
        phase_75.frames_received,
        phase_75.capture_width,
        phase_75.capture_height,
        phase_75.encoded_width,
        phase_75.encoded_height,
        phase_75.fps,
        phase_75.kbps,
        phase_75.rtt_ms,
    );

    // Test 4: Dynamic resize 50% Q55 24fps
    client.update_config(StreamConfig {
        jpeg_quality: 55,
        target_fps: 24,
        scale_percent: 50,
        audio_enabled: true,
    });
    std::thread::sleep(Duration::from_millis(250));
    let start_seq_50 = phase_75.last_seq;
    let phase_50 = collect_phase(
        &client,
        Duration::from_millis(2500),
        start_seq_50,
        0.60,
        &out_dir.join("03_remote_desktop_50pct_q55.png"),
    )?;
    println!(
        "Test 4 (50% Q55 24fps): frames={}, {}x{} -> {}x{}, fps={:.1}, kbps={:.1}, rtt={:?}ms",
        phase_50.frames_received,
        phase_50.capture_width,
        phase_50.capture_height,
        phase_50.encoded_width,
        phase_50.encoded_height,
        phase_50.fps,
        phase_50.kbps,
        phase_50.rtt_ms,
    );

    // Test 5: Remote mouse absolute + relative input injection
    client.send_input(InputEvent::MouseMove { x: 0.35, y: 0.35 });
    std::thread::sleep(Duration::from_millis(150));
    client.send_input(InputEvent::MouseMoveRel { dx: 18, dy: -10 });
    std::thread::sleep(Duration::from_millis(150));
    client.send_input(InputEvent::MouseMove { x: 0.65, y: 0.65 });
    std::thread::sleep(Duration::from_millis(200));
    client.send_input(InputEvent::ReleaseAllKeys);
    std::thread::sleep(Duration::from_millis(150));
    let final_stats = client.stats();
    client.disconnect();
    println!("Test 5 (Mouse Injection): sent abs + rel (18,-10) + ReleaseAllKeys");
    println!(
        "Link & Audio Summary: proto='{}' link='{}' ({} -> {}), loss={:.2}%, q={}, fec=1/{}, fec_rec={}, dirty_frames={}, rx={}B, tx={}B, audio_frames={}, audio_kbps={:.1}, audio_peak_rms={:.1}",
        final_stats.protocol_label,
        final_stats.link_info.mode_label,
        final_stats.link_info.local_addr,
        final_stats.link_info.peer_addr,
        final_stats.loss_rate_pct,
        final_stats.effective_quality,
        final_stats.fec_group_size,
        final_stats.fec_recovered_shards,
        final_stats.dirty_rect_frames,
        final_stats.total_rx_bytes,
        final_stats.total_tx_bytes,
        final_stats.audio_frames_received,
        final_stats.audio_kbps,
        final_stats.audio_peak_rms,
    );

    let metrics_json = format!(
        r#"{{
  "target_addr": "{addr}",
  "wrong_password_rejected": {wrong_rejected},
  "wrong_password_reason": {},
  "host_name": {},
  "protocol_label": {},
  "link_mode": {},
  "local_addr": {},
  "peer_addr": {},
  "loss_rate_pct": {:.2},
  "effective_quality": {},
  "fec_group_size": {},
  "fec_recovered_shards": {},
  "dirty_rect_frames": {},
  "total_rx_bytes": {},
  "total_tx_bytes": {},
  "audio_frames_received": {},
  "audio_kbps": {:.2},
  "audio_peak_rms": {:.2},
  "phase_100pct_q85": {{
    "frames_received": {},
    "capture_width": {},
    "capture_height": {},
    "encoded_width": {},
    "encoded_height": {},
    "fps": {:.2},
    "kbps": {:.2},
    "rtt_ms": {},
    "png_bytes": {}
  }},
  "phase_75pct_q70": {{
    "frames_received": {},
    "capture_width": {},
    "capture_height": {},
    "encoded_width": {},
    "encoded_height": {},
    "fps": {:.2},
    "kbps": {:.2},
    "rtt_ms": {},
    "png_bytes": {}
  }},
  "phase_50pct_q55": {{
    "frames_received": {},
    "capture_width": {},
    "capture_height": {},
    "encoded_width": {},
    "encoded_height": {},
    "fps": {:.2},
    "kbps": {:.2},
    "rtt_ms": {},
    "png_bytes": {}
  }}
}}
"#,
        json_opt_str(wrong_reason.as_deref()),
        json_str(&phase_100.host_name),
        json_str(&final_stats.protocol_label),
        json_str(&final_stats.link_info.mode_label),
        json_str(&final_stats.link_info.local_addr),
        json_str(&final_stats.link_info.peer_addr),
        final_stats.loss_rate_pct,
        final_stats.effective_quality,
        final_stats.fec_group_size,
        final_stats.fec_recovered_shards,
        final_stats.dirty_rect_frames,
        final_stats.total_rx_bytes,
        final_stats.total_tx_bytes,
        final_stats.audio_frames_received,
        final_stats.audio_kbps,
        final_stats.audio_peak_rms,
        phase_100.frames_received,
        phase_100.capture_width,
        phase_100.capture_height,
        phase_100.encoded_width,
        phase_100.encoded_height,
        phase_100.fps,
        phase_100.kbps,
        json_opt_u64(phase_100.rtt_ms),
        phase_100.png_bytes,
        phase_75.frames_received,
        phase_75.capture_width,
        phase_75.capture_height,
        phase_75.encoded_width,
        phase_75.encoded_height,
        phase_75.fps,
        phase_75.kbps,
        json_opt_u64(phase_75.rtt_ms),
        phase_75.png_bytes,
        phase_50.frames_received,
        phase_50.capture_width,
        phase_50.capture_height,
        phase_50.encoded_width,
        phase_50.encoded_height,
        phase_50.fps,
        phase_50.kbps,
        json_opt_u64(phase_50.rtt_ms),
        phase_50.png_bytes,
    );
    fs::write(out_dir.join("probe_metrics.json"), metrics_json)?;
    Ok(())
}

fn test_wrong_password(addr: &str, rt: &tokio::runtime::Handle) -> (bool, Option<String>) {
    let client = ClientHandle::connect(
        Endpoint::DirectUdp {
            addr: addr.to_string(),
        },
        "wrong-password-test".to_string(),
        StreamConfig::default(),
        None,
        rt,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match client.state() {
            ClientState::Disconnected(reason) => return (true, reason),
            ClientState::Connected => {
                client.disconnect();
                return (false, Some("unexpectedly connected".into()));
            }
            ClientState::Connecting => std::thread::sleep(Duration::from_millis(25)),
        }
    }
    client.disconnect();
    (false, Some("timed out waiting for rejection".into()))
}

struct PhaseMetrics {
    host_name: String,
    frames_received: u32,
    last_seq: u64,
    capture_width: u32,
    capture_height: u32,
    encoded_width: u32,
    encoded_height: u32,
    fps: f32,
    kbps: f32,
    rtt_ms: Option<u64>,
    png_bytes: u64,
}

fn collect_phase(
    client: &ClientHandle,
    duration: Duration,
    mut last_seq: u64,
    base_pos: f32,
    png_path: &Path,
) -> anyhow::Result<PhaseMetrics> {
    let start = Instant::now();
    let mut frames_received = 0u32;
    let mut latest = None;
    let mut step = 0u32;
    let mut last_nudge = Instant::now() - Duration::from_secs(1);

    while start.elapsed() < duration {
        if let ClientState::Disconnected(reason) = client.state() {
            anyhow::bail!("disconnected mid-phase: {reason:?}");
        }
        // Nudge pointer slightly so DXGI desktop duplication emits live frames even on an idle desktop.
        if last_nudge.elapsed() >= Duration::from_millis(120) {
            let delta = ((step % 4) as f32) * 0.01;
            client.send_input(InputEvent::MouseMove {
                x: base_pos + delta,
                y: base_pos + delta,
            });
            step += 1;
            last_nudge = Instant::now();
        }
        if let Some(frame) = client.latest_frame_if_newer(last_seq) {
            last_seq = frame.seq;
            frames_received += 1;
            latest = Some(frame);
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let frame = latest.ok_or_else(|| anyhow::anyhow!("no decoded video frame received in phase"))?;
    let stats = client.stats();
    let png_bytes = save_color_image_png(&frame, png_path)?;

    Ok(PhaseMetrics {
        host_name: stats.host_name,
        frames_received,
        last_seq,
        capture_width: frame.capture_width,
        capture_height: frame.capture_height,
        encoded_width: frame.width,
        encoded_height: frame.height,
        fps: stats.fps,
        kbps: stats.kbps,
        rtt_ms: stats.rtt_ms,
        png_bytes,
    })
}

fn save_color_image_png(frame: &remote_window::client::DecodedFrame, path: &Path) -> anyhow::Result<u64> {
    let w = frame.width as u32;
    let h = frame.height as u32;
    let mut rgba = frame.bgra.clone();
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let file = File::create(path)?;
    let writer = BufWriter::new(file);
    let mut encoder = Encoder::new(writer, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header()?;
    png_writer.write_image_data(&rgba)?;
    drop(png_writer);
    Ok(fs::metadata(path)?.len())
}

fn json_str(s: &str) -> String {
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    format!("\"{escaped}\"")
}

fn json_opt_str(s: Option<&str>) -> String {
    match s {
        Some(v) => json_str(v),
        None => "null".to_string(),
    }
}

fn json_opt_u64(v: Option<u64>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "null".to_string(),
    }
}
