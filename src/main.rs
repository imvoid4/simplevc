mod mic;

use mic::Recorder;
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

    for frame in frame_rx.iter() {
        for chunk in frame.chunks(480) {
            let bytes: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
            conn.send_datagram(bytes)?;
        }
    }

    recorder.stop()
}
