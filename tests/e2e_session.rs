use remote_window::audio::SyntheticAudioCapturer;
use remote_window::capture::SyntheticCapturer;
use remote_window::client::{ClientHandle, ClientState};
use remote_window::host::{AudioCapturerFactory, CapturerFactory, HostConfig, HostHandle, OrderedInputBuffer};
use remote_window::diagnostics;
use remote_window::protocol::{ClientMessage, InputEvent, StreamConfig};
use remote_window::transport::udp::probe_udp_host;
use remote_window::transport::Endpoint;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn end_to_end_udp_v4_auth_fec_dirty_rect_audio_mouse_and_passwordless_reconnect() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    let capturer_factory: CapturerFactory =
        Arc::new(|| Ok(Box::new(SyntheticCapturer::new(320, 240))));
    let audio_factory: AudioCapturerFactory =
        Arc::new(|| Ok(Box::new(SyntheticAudioCapturer::new())));

    let mut host = HostHandle::start_with_factories(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            password: "test-pass-88".to_string(),
            persist_trust: false,
        },
        capturer_factory,
        audio_factory,
        rt.handle(),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    let listen_addr = loop {
        let st = host.status();
        if !st.listening_addr.is_empty() {
            break st.listening_addr;
        }
        assert!(
            Instant::now() < deadline,
            "host failed to start listening: {:?}",
            st.last_error
        );
        std::thread::sleep(Duration::from_millis(25));
    };

    // 0. UDP probe should respond online without occupying active session.
    let rtt = rt
        .block_on(probe_udp_host(&listen_addr, Duration::from_secs(2)))
        .expect("UDP host probe should respond");
    assert!(rtt < 2000);

    // 1. Verify wrong password is rejected cleanly over UDP v4.
    let bad_client = ClientHandle::connect_with_options(
        Endpoint::DirectUdp {
            addr: listen_addr.clone(),
        },
        "wrong-password".to_string(),
        StreamConfig::default(),
        false,
        None,
        rt.handle(),
    );

    let auth_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match bad_client.state() {
            ClientState::Disconnected(Some(reason)) => {
                assert!(
                    reason.contains("密码") || reason.contains("拒绝"),
                    "unexpected rejection reason: {reason}"
                );
                break;
            }
            ClientState::Connected => panic!("wrong password must not succeed"),
            _ => {
                assert!(
                    Instant::now() < auth_deadline,
                    "wrong password test timed out"
                );
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
    drop(bad_client);

    // 2. Connect with password + client_id under simulated 8% UDP shard loss to verify
    //    adaptive FEC + IMA-ADPCM audio + relative/abs mouse + stats + trust token issuance.
    let client_id = "test-device-cid-01".to_string();
    let client = ClientHandle::connect_with_simulation(
        Endpoint::DirectUdp {
            addr: listen_addr.clone(),
        },
        "test-pass-88".to_string(),
        None,
        client_id.clone(),
        "Test-Laptop".to_string(),
        StreamConfig {
            jpeg_quality: 75,
            target_fps: 24,
            scale_percent: 100,
            audio_enabled: true,
        },
        false,
        8, // simulate 8% UDP packet loss on video shards!
        None,
        rt.handle(),
    );

    let frame_deadline = Instant::now() + Duration::from_secs(10);
    let mut got_frame = false;
    let mut got_pong = false;
    let mut got_audio = false;
    let mut sent_inputs = false;

    while Instant::now() < frame_deadline {
        match client.state() {
            ClientState::Disconnected(reason) => {
                panic!("client disconnected unexpectedly: {reason:?}");
            }
            ClientState::Connected => {
                if !sent_inputs {
                    client.update_config(StreamConfig {
                        jpeg_quality: 70,
                        target_fps: 30,
                        scale_percent: 75,
                        audio_enabled: true,
                    });
                    client.send_input(InputEvent::MouseMove { x: 0.4, y: 0.5 });
                    client.send_input(InputEvent::MouseMoveRel { dx: 12, dy: -8 });
                    client.send(ClientMessage::Ping {
                        seq: 99,
                        timestamp_ms: 1,
                    });
                    sent_inputs = true;
                }
                if let Some(frame) = client.latest_frame_if_newer(0) {
                    assert!(frame.capture_width > 0 && frame.capture_height > 0);
                    assert!(frame.width > 0 && frame.height > 0);
                    assert_eq!(
                        frame.rgba.len(),
                        (frame.width as usize) * (frame.height as usize) * 4
                    );
                    got_frame = true;
                }
                let stats = client.stats();
                if stats.rtt_ms.is_some() {
                    got_pong = true;
                }
                if stats.audio_frames_received > 0 && stats.audio_peak_rms > 500.0 {
                    got_audio = true;
                }
                if got_frame && got_pong && got_audio && stats.total_video_frames >= 5 {
                    assert_eq!(stats.protocol_label, "UDP v4");
                    assert_eq!(stats.codec_mode, "H264");
                    assert!(stats.link_info.mode_label.contains("UDP"));
                    assert!((0.0..=100.0).contains(&stats.loss_rate_pct));
                    assert!(stats.total_rx_bytes > 0);
                    assert!(stats.total_tx_bytes > 0);
                    break;
                }
            }
            ClientState::Connecting => {}
        }
        std::thread::sleep(Duration::from_millis(40));
    }

    assert!(got_frame, "expected decoded VideoFrame over UDP v4");
    assert!(got_pong, "expected RTT update from UDP Pong");
    assert!(
        got_audio,
        "expected non-silent IMA-ADPCM AudioPacket stream"
    );

    let first_stats = client.stats();
    assert_eq!(first_stats.codec_mode, "H264");
    let issued_token = first_stats
        .issued_trust_token
        .clone()
        .expect("expected issued trust token on first password login");
    let log_entry = client.build_session_log_entry(&listen_addr);
    assert!(log_entry.total_rx_bytes > 0 && log_entry.total_tx_bytes > 0);
    assert_eq!(log_entry.codec_mode, "H264");
    assert!(
        !diagnostics::recent_events(50).is_empty(),
        "expected diagnostics events recorded during E2E session"
    );

    client.disconnect();
    std::thread::sleep(Duration::from_millis(150));

    // 3. Reconnect WITHOUT password using the issued TrustedToken over UDP v4.
    let token_client = ClientHandle::connect_ex(
        Endpoint::DirectUdp { addr: listen_addr },
        String::new(), // empty password: must succeed purely via trust token!
        Some(issued_token),
        client_id,
        "Test-Laptop".to_string(),
        StreamConfig::default(),
        false,
        None,
        rt.handle(),
    );

    let tok_deadline = Instant::now() + Duration::from_secs(6);
    let mut token_connected = false;
    while Instant::now() < tok_deadline {
        match token_client.state() {
            ClientState::Connected => {
                assert!(token_client.stats().used_passwordless_token);
                if token_client.latest_frame_if_newer(0).is_some() {
                    token_connected = true;
                    break;
                }
            }
            ClientState::Disconnected(reason) => {
                panic!("passwordless trusted reconnect failed: {reason:?}");
            }
            ClientState::Connecting => {}
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        token_connected,
        "expected passwordless TrustedToken UDP connection to receive video frames"
    );

    token_client.disconnect();
    host.stop();
}

#[test]
fn end_to_end_tcp_v4_h264_and_clipboard_sync() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    let capturer_factory: CapturerFactory =
        Arc::new(|| Ok(Box::new(SyntheticCapturer::new(320, 240))));
    let audio_factory: AudioCapturerFactory =
        Arc::new(|| Ok(Box::new(SyntheticAudioCapturer::new())));

    let mut host = HostHandle::start_with_factories(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            password: "tcp-pass-99".to_string(),
            persist_trust: false,
        },
        capturer_factory,
        audio_factory,
        rt.handle(),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    let listen_addr = loop {
        let st = host.status();
        if !st.listening_addr.is_empty() {
            assert_eq!(st.transport_proto, "UDP+TCP");
            break st.listening_addr;
        }
        assert!(Instant::now() < deadline, "host failed to start listening");
        std::thread::sleep(Duration::from_millis(25));
    };

    let client = ClientHandle::connect_ex(
        Endpoint::DirectTcp { addr: listen_addr },
        "tcp-pass-99".to_string(),
        None,
        "tcp-client-01".to_string(),
        "TCP-Test".to_string(),
        StreamConfig {
            jpeg_quality: 75,
            target_fps: 24,
            scale_percent: 100,
            audio_enabled: true,
        },
        false,
        None,
        rt.handle(),
    );

    let frame_deadline = Instant::now() + Duration::from_secs(8);
    let mut sent_clip = false;
    while Instant::now() < frame_deadline {
        match client.state() {
            ClientState::Disconnected(r) => panic!("TCP client disconnected: {r:?}"),
            ClientState::Connected => {
                if !sent_clip {
                    client.send_clipboard_text("Hello TCP Clipboard 中文".to_string());
                    sent_clip = true;
                }
                let st = client.stats();
                if st.total_video_frames >= 3 && st.rtt_ms.is_some() {
                    assert_eq!(st.protocol_label, "TCP v4");
                    assert_eq!(st.codec_mode, "H264");
                    assert_eq!(st.loss_rate_pct, 0.0);
                    assert!(st.link_info.mode_label.contains("TCP"));
                    assert!(st.clipboard_sync_count >= 1);
                    break;
                }
            }
            ClientState::Connecting => {}
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let st = client.stats();
    assert!(st.total_video_frames >= 3, "expected >=3 H.264 frames over TCP v4, got {}", st.total_video_frames);

    client.disconnect();
    host.stop();
}

#[test]
fn ordered_input_buffer_delivers_out_of_order_key_events_in_sequence() {
    let mut buf = OrderedInputBuffer::new();
    let t0 = Instant::now();
    // Simulate KeyUp(seq=2) arriving before KeyDown(seq=1)
    let (ready2, _) = buf.push(
        2,
        InputEvent::Key {
            vk: 0x41,
            pressed: false,
        },
        t0,
    );
    assert!(ready2.is_empty(), "seq=2 must wait for seq=1");
    assert_eq!(buf.reorder_count, 1);

    let (ready1, _) = buf.push(
        1,
        InputEvent::Key {
            vk: 0x41,
            pressed: true,
        },
        t0 + Duration::from_millis(5),
    );
    assert_eq!(ready1.len(), 2);
    assert_eq!(
        ready1[0],
        InputEvent::Key {
            vk: 0x41,
            pressed: true
        }
    );
    assert_eq!(
        ready1[1],
        InputEvent::Key {
            vk: 0x41,
            pressed: false
        }
    );

    // Simulate seq=3 lost forever; seq=4 arrives and flushes after 40ms timeout
    let (ready4, _) = buf.push(
        4,
        InputEvent::Key {
            vk: 0x42,
            pressed: true,
        },
        t0 + Duration::from_millis(10),
    );
    assert!(ready4.is_empty());
    let flushed = buf.flush_timed_out(Duration::from_millis(40), t0 + Duration::from_millis(55));
    assert_eq!(
        flushed,
        vec![InputEvent::Key {
            vk: 0x42,
            pressed: true
        }]
    );
}
