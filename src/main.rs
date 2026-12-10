mod mic;

use mic::Recorder;
use opus::{Application, Channels, Encoder};
use wtransport::{ClientConfig, Endpoint};

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    println!("Hello, world!");

    let config = ClientConfig::builder()
        .with_bind_default()
        .with_no_cert_validation()
        .build();
    let conn = Endpoint::client(config)?
        .connect("https://127.0.0.1:4433")
        .await?;

    let (frame_tx, frame_rx) = std::sync::mpsc::channel();
    let recorder = Recorder::start(frame_tx);

    let mut enc = Encoder::new(48000, Channels::Mono, Application::Voip)?;
    let mut pending: Vec<i16> = Vec::new();
    let mut out = [0u8; 1000];

    for frame in frame_rx.iter() {
        pending.extend(frame);
        while pending.len() >= 960 {
            let n = enc.encode(&pending[..960], &mut out)?;
            conn.send_datagram(&out[..n])?;
            pending.drain(..960);
        }
    }

    recorder.stop()
}
