use remote_window::audio::SyntheticAudioCapturer;
use remote_window::capture::SyntheticCapturer;
use remote_window::client::{ClientHandle, ClientState};
use remote_window::host::{AudioCapturerFactory, CapturerFactory, HostConfig, HostHandle};
use remote_window::protocol::{ClientMessage, StreamConfig};
use remote_window::transport::Endpoint;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn end_to_end_auth_trust_token_privacy_audio_and_stats() {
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

    // 1. Verify wrong password is rejected cleanly.
    let bad_client = ClientHandle::connect_with_options(
        Endpoint::DirectTcp {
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

    // 2. Connect with password + client_id to earn a trust token, verify video/audio/privacy/bytes.
    let client_id = "test-device-cid-01".to_string();
    let client = ClientHandle::connect_ex(
        Endpoint::DirectTcp {
            addr: listen_addr.clone(),
        },
        "test-pass-88".to_string(),
        None,
        client_id.clone(),
        "Test-Laptop".to_string(),
        StreamConfig {
            jpeg_quality: 60,
            target_fps: 20,
            scale_percent: 50,
            audio_enabled: true,
        },
        false,
        None,
        rt.handle(),
    );

    let frame_deadline = Instant::now() + Duration::from_secs(10);
    let mut got_frame = false;
    let mut got_pong = false;
    let mut got_audio = false;
    let mut sent_ping = false;

    while Instant::now() < frame_deadline {
        match client.state() {
            ClientState::Disconnected(reason) => {
                panic!("client disconnected unexpectedly: {reason:?}");
            }
            ClientState::Connected => {
                if !sent_ping {
                    client.update_config(StreamConfig {
                        jpeg_quality: 65,
                        target_fps: 25,
                        scale_percent: 50,
                        audio_enabled: true,
                    });
                    client.send(ClientMessage::Ping {
                        seq: 99,
                        timestamp_ms: 1,
                    });
                    sent_ping = true;
                }
                if let Some(frame) = client.latest_frame_if_newer(0) {
                    assert!(frame.capture_width > 0 && frame.capture_height > 0);
                    assert!(frame.image.width() > 0 && frame.image.height() > 0);
                    got_frame = true;
                }
                let stats = client.stats();
                if stats.rtt_ms.is_some() {
                    got_pong = true;
                }
                if stats.audio_frames_received > 0 && stats.audio_peak_rms > 500.0 {
                    got_audio = true;
                }
                if got_frame && got_pong && got_audio {
                    assert!(!stats.link_info.mode_label.is_empty());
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

    assert!(got_frame, "expected at least one decoded VideoFrame");
    assert!(got_pong, "expected RTT update from Pong");
    assert!(got_audio, "expected non-silent synthetic AudioFrame stream");

    let first_stats = client.stats();
    let issued_token = first_stats
        .issued_trust_token
        .clone()
        .expect("expected issued trust token on first password login");
    let log_entry = client.build_session_log_entry(&listen_addr);
    assert!(log_entry.total_rx_bytes > 0 && log_entry.total_tx_bytes > 0);

    client.disconnect();
    std::thread::sleep(Duration::from_millis(150));

    // 3. Reconnect WITHOUT password using the issued TrustedToken.
    let token_client = ClientHandle::connect_ex(
        Endpoint::DirectTcp { addr: listen_addr },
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
        "expected passwordless TrustedToken connection to receive video frames"
    );

    token_client.disconnect();
    host.stop();
}
