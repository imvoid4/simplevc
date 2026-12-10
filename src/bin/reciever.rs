use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use wtransport::{Endpoint, Identity, ServerConfig};

type Wire = i16;
type Queue = Arc<Mutex<VecDeque<Wire>>>;

const PREBUFFER: usize = 2800;
const MAX_QUEUE: usize = 9600;

fn build_output<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    queue: Queue,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + FromSample<Wire>,
{
    let channels = config.channels as usize;
    let mut playing = false;

    let stream = device.build_output_stream(
        *config,
        move |out: &mut [T], _: &_| {
            let mut q = queue.lock().unwrap();
            if q.len() >= PREBUFFER {
                playing = true;
            }
            // copy each mono sample to every output channel
            for frame in out.chunks_mut(channels) {
                let s = if playing { q.pop_front() } else { None };
                if s.is_none() {
                    playing = false;
                }
                frame.fill(T::from_sample(s.unwrap_or_default()));
            }
        },
        |e| eprintln!("audio error: {e}"),
        None,
    )?;
    Ok(stream)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let queue: Queue = Arc::default();

    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("no output device"))?;
    let supported = device.default_output_config()?;
    println!("output: {supported:?}");
    let config = supported.config();

    let stream = match supported.sample_format() {
        SampleFormat::F32 => build_output::<f32>(&device, &config, queue.clone())?,
        SampleFormat::I16 => build_output::<i16>(&device, &config, queue.clone())?,
        SampleFormat::I32 => build_output::<i32>(&device, &config, queue.clone())?,
        other => anyhow::bail!("unsupported format: {other}"),
    };
    stream.play()?;

    let server_config = ServerConfig::builder()
        .with_bind_default(4433)
        .with_identity(Identity::self_signed(["localhost"])?)
        .build();
    let server = Endpoint::server(server_config)?;
    println!("listening on 4433");

    let conn = server.accept().await.await?.accept().await?;
    println!("connected");

    loop {
        let dgram = conn.receive_datagram().await?;
        let mut q = queue.lock().unwrap();
        q.extend(
            dgram
                .payload()
                .chunks_exact(size_of::<Wire>())
                .map(|b| Wire::from_le_bytes(b.try_into().unwrap())),
        );
        let excess = q.len().saturating_sub(MAX_QUEUE);
        q.drain(..excess);
    }
}
