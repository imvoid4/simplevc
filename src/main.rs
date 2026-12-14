mod e2ee;
mod jitterbuffer;
mod mic;
mod playback;

use e2ee::E2EE;
use jitterbuffer::JitterBuffer;
use mic::{Recorder, send_audio};
use opus::{Application, Channels, Encoder};
use wtransport::{ClientConfig, Endpoint};

use hkdf::Hkdf;
use sha2::Sha256;

use inquire::{Select, Text, validator::Validation};

use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    let room_code_validator = |input: &str| {
        if input.chars().count() != 32 {
            Ok(Validation::Invalid("Room code must be 32 chars".into()))
        } else {
            Ok(Validation::Valid)
        }
    };

    let room_code = Text::new("Enter the room code: ")
        .with_validator(room_code_validator)
        .prompt()?;

    println!("Connecting to server...");

    let config = ClientConfig::builder()
        .with_bind_default()
        .with_no_cert_validation()
        .build();

    let endpoint = Endpoint::client(config)?;

    let conn = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        endpoint.connect("https://127.0.0.1:4433"),
    )
    .await
    {
        Ok(result) => result?,
        Err(_) => anyhow::bail!("Connection timed out"),
    };

    let mut tcp = conn.open_bi().await?.await?;

    // request to join (or create if not existing) the room with the given code

    let hk = Hkdf::<Sha256>::new(None, &room_code.as_bytes());
    let mut routing_code = [0u8; 32];
    hk.expand(b"routing-code", &mut routing_code)?;

    println!("Joining room...");

    tcp.0.write_all(&routing_code).await?;

    println!("Joined room.");

    let mut seq = 0;

    let suppress_noise = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (frame_tx, frame_rx) = std::sync::mpsc::channel();
    let recorder = Recorder::start(frame_tx, None);
    let mut jbuf = JitterBuffer::new(4);

    let (playback_cmd_tx, playback_cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let conn_cloned = conn.clone();
    let room_code_cloned = room_code.clone();
    tokio::spawn(async move {
        let e2ee = E2EE::new(room_code_cloned);
        if let Err(e) =
            playback::play_recieved(&conn_cloned, &e2ee, &mut jbuf, playback_cmd_rx).await
        {
            eprintln!("playback error: {e:#}");
        }
    });

    let conn_send = conn.clone();
    let e2ee_send = E2EE::new(&room_code);
    let suppress_noise_send = suppress_noise.clone();
    let send_handle = std::thread::spawn(move || -> anyhow::Result<()> {
        let mut enc = Encoder::new(48000, Channels::Mono, Application::Voip)?;
        let mut out = [0u8; 1030];
        let mut denoise = nnnoiseless::DenoiseState::new();
        send_audio(
            &conn_send,
            &frame_rx,
            &mut enc,
            &mut out,
            &e2ee_send,
            suppress_noise_send,
            &mut *denoise,
            &mut seq,
        )
    });

    loop {
        let ns = suppress_noise.load(std::sync::atomic::Ordering::Relaxed);
        let noise_label = format!(
            "Toggle noise suppression (currently {})",
            if ns { "on" } else { "off" }
        );
        let choices = vec![
            "Switch input device",
            "Switch output device",
            noise_label.as_str(),
            "Quit",
        ];
        let choice = match Select::new("Room menu:", choices).prompt() {
            Ok(c) => c,
            Err(_) => break,
        };
        match choice {
            "Switch input device" => {
                let mut devices = mic::list_input_devices().unwrap_or_default();
                if devices.is_empty() {
                    println!("No input devices found.");
                    continue;
                }
                devices.insert(0, "System default".to_string());
                if let Ok(selected) = Select::new("Input device:", devices.clone()).prompt() {
                    let name = if selected == "System default" {
                        None
                    } else {
                        Some(selected)
                    };
                    if let Err(e) = recorder.set_device(name) {
                        eprintln!("failed to switch input: {e:#}");
                    }
                }
            }
            "Switch output device" => {
                let mut devices = playback::list_output_devices().unwrap_or_default();
                if devices.is_empty() {
                    println!("No output devices found.");
                    continue;
                }
                devices.insert(0, "System default".to_string());
                if let Ok(selected) = Select::new("Output device:", devices.clone()).prompt() {
                    let name = if selected == "System default" {
                        None
                    } else {
                        Some(selected)
                    };
                    let _ = playback_cmd_tx.send(playback::PlaybackCommand::SetDevice(name));
                }
            }
            "Quit" => break,
            _ if choice.starts_with("Toggle noise suppression") => {
                let new = !suppress_noise.load(std::sync::atomic::Ordering::Relaxed);
                suppress_noise.store(new, std::sync::atomic::Ordering::Relaxed);
                println!(
                    "Noise suppression {}.",
                    if new { "enabled" } else { "disabled" }
                );
            }
            _ => {}
        }

        if send_handle.is_finished() {
            break;
        }
    }

    drop(playback_cmd_tx);
    let _ = recorder.stop();
    conn.close(0u32.into(), b"bye");
    match send_handle.join() {
        Ok(r) => {
            let _ = r;
        }
        Err(_) => {}
    }
    Ok(())
}
