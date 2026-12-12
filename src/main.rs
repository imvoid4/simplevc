mod e2ee;
mod mic;
mod playback;

use e2ee::E2EE;
use mic::{Recorder, send_audio};
use opus::{Application, Channels, Encoder};
use wtransport::{ClientConfig, Endpoint};

use std::env::args;

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    let args: Vec<String> = args().collect();

    if args.len() < 2 {
        eprintln!("You must provide a room to join");
        eprintln!("Usage: vc <room ID>");
        return Ok(());
    }

    let config = ClientConfig::builder()
        .with_bind_default()
        .with_no_cert_validation()
        .build();
    let conn = Endpoint::client(config)?
        .connect("https://127.0.0.1:4433")
        .await?;

    let mut tcp = conn.open_bi().await?.await?;

    // request to join (or create if not existing) the room with the given code

    let room_code = &args[1];

    tcp.0.write_all(room_code.as_bytes()).await?;

    let (frame_tx, frame_rx) = std::sync::mpsc::channel();
    let recorder = Recorder::start(frame_tx);

    let mut enc = Encoder::new(48000, Channels::Mono, Application::Voip)?;
    let mut out = [0u8; 1030]; // 1000 audio bytes + 12 nonce + 16 tag + 2 left over because I am
    // too lazy to change back to 1028 and I can't add

    let e2ee = E2EE::new();

    let conn_cloned = conn.clone();
    tokio::spawn(async move {
        // conn_cloned is moved out of main here
        playback::play_recieved(&conn_cloned).await?;
        Ok::<_, anyhow::Error>(())
    });

    loop {
        send_audio(&conn, &frame_rx, &mut enc, &mut out, &e2ee)?;
    }

    #[allow(unreachable_code)]
    recorder.stop()
}
