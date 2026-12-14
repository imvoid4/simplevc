// playback.rs

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chacha20poly1305::Nonce;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use opus::{Channels, Decoder};
use wtransport::Connection;

use crate::e2ee::E2EE;
use crate::jitterbuffer::{JitterBuffer, Pop};

type Wire = i16;
type Queue = Arc<Mutex<VecDeque<Wire>>>;

const PREBUFFER: usize = 960;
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

pub fn list_output_devices() -> anyhow::Result<Vec<String>> {
    let host = cpal::default_host();
    let mut out = Vec::new();
    for d in host.output_devices()? {
        let name = d
            .description()
            .map(|x| x.name().to_string())
            .unwrap_or_else(|_| {
                d.id()
                    .map(|id| id.to_string())
                    .unwrap_or_else(|_| "<unknown>".to_string())
            });
        out.push(name);
    }
    Ok(out)
}

fn open_output_stream(device_name: Option<&str>, queue: Queue) -> anyhow::Result<cpal::Stream> {
    let host = cpal::default_host();
    let device = match device_name {
        Some(name) => {
            let mut found = None;
            for d in host.output_devices()? {
                let n = d
                    .description()
                    .map(|x| x.name().to_string())
                    .unwrap_or_else(|_| d.id().map(|id| id.to_string()).unwrap_or_default());
                if n == name {
                    found = Some(d);
                    break;
                }
            }
            found.ok_or_else(|| anyhow::anyhow!("output device not found: {name}"))?
        }
        None => host
            .default_output_device()
            .ok_or_else(|| anyhow::anyhow!("no output device"))?,
    };
    let supported = device.default_output_config()?;
    //let name = device
    //    .description()
    //    .map(|d| d.name().to_string())
    //    .unwrap_or_else(|_| "<unknown>".to_string());
    //println!("output: {name} ({supported:?})");
    let config = supported.config();

    let stream = match supported.sample_format() {
        SampleFormat::F32 => build_output::<f32>(&device, &config, queue)?,
        SampleFormat::I16 => build_output::<i16>(&device, &config, queue)?,
        SampleFormat::I32 => build_output::<i32>(&device, &config, queue)?,
        other => anyhow::bail!("unsupported format: {other}"),
    };
    stream.play()?;
    Ok(stream)
}

pub enum PlaybackCommand {
    SetDevice(Option<String>),
}

pub async fn play_recieved(
    conn: &Connection,
    e2ee: &E2EE,
    jbuf: &mut JitterBuffer,
    mut cmd_rx: tokio::sync::mpsc::UnboundedReceiver<PlaybackCommand>,
) -> anyhow::Result<()> {
    let queue: Queue = Arc::default();
    let mut _stream = open_output_stream(None, queue.clone())?;

    let mut dec = Decoder::new(48000, Channels::Mono)?;
    let mut pcm = [0i16; 5760]; // largest possible frame
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(PlaybackCommand::SetDevice(name)) => {
                        match open_output_stream(name.as_deref(), queue.clone()) {
                            Ok(s) => { _stream = s; }
                            Err(e) => eprintln!("failed to switch output device: {e:#}"),
                        }
                    }
                    None => return Ok(()),
                }
            }
            dgram = conn.receive_datagram() => {
                let dgram = dgram?;
                let bytes = dgram.payload();
                if bytes.len() < 12 + 8 { continue; }

                let nonce_bytes: [u8; 12] = bytes[..12].try_into()?;
                let nonce = Nonce::from(nonce_bytes);

                let decrypted = match e2ee.decrypt(&bytes[12..].as_ref(), &nonce) {
                    Ok(v) => v,
                    Err(e) => { eprintln!("decrypt failed: {e:#}"); continue; }
                };
                if decrypted.len() < 8 { continue; }

                let (seq_bytes, opus) = decrypted.split_at(8);
                let seq = u64::from_be_bytes(seq_bytes.try_into()?);
                let n = match dec.decode(opus, &mut pcm, false) {
                    Ok(n) => n,
                    Err(e) => { eprintln!("decode failed: {e}"); continue; }
                };
                jbuf.push(seq, pcm[..n].to_vec());
            }
            _ = tick.tick() => {
                match jbuf.pop() {
                    Pop::NotReady => {}
                    Pop::Frame(frame) => {
                        let mut q = queue.lock().unwrap();
                        q.extend(frame);
                        let excess = q.len().saturating_sub(MAX_QUEUE);
                        q.drain(..excess);
                    }
                    Pop::Missing => {
                        let n = match dec.decode(&[], &mut pcm, false) {
                            Ok(n) => n,
                            Err(e) => { eprintln!("plc decode failed: {e}"); continue; }
                        };
                        let mut q = queue.lock().unwrap();
                        q.extend(&pcm[..n]);
                        let excess = q.len().saturating_sub(MAX_QUEUE);
                        q.drain(..excess);
                    }
                }
            }
        }
    }
}
