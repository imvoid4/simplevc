// mic.rs

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use opus::Encoder;

use wtransport::Connection;

use crate::e2ee::E2EE;

pub enum RecorderCommand {
    SetDevice(Option<String>),
    Stop,
}

pub struct Recorder {
    cmd_tx: Sender<RecorderCommand>,
    thread: JoinHandle<anyhow::Result<()>>,
}

impl Recorder {
    pub fn start(frame_tx: Sender<Vec<i16>>, device_name: Option<String>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let thread = thread::spawn(move || record(frame_tx, cmd_rx, device_name));
        Self { cmd_tx, thread }
    }

    pub fn set_device(&self, name: Option<String>) -> anyhow::Result<()> {
        self.cmd_tx
            .send(RecorderCommand::SetDevice(name))
            .map_err(|_| anyhow::anyhow!("recorder thread is not running"))
    }

    pub fn stop(self) -> anyhow::Result<()> {
        let _ = self.cmd_tx.send(RecorderCommand::Stop);
        self.thread
            .join()
            .map_err(|_| anyhow::anyhow!("recorder thread panicked"))?
    }
}

pub fn list_input_devices() -> anyhow::Result<Vec<String>> {
    let host = cpal::default_host();
    let mut out = Vec::new();
    for d in host.input_devices()? {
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

fn open_input_stream(
    device_name: Option<&str>,
) -> anyhow::Result<(cpal::Stream, Receiver<Vec<i16>>, usize)> {
    let host = cpal::default_host();
    let device = match device_name {
        Some(name) => {
            let mut found = None;
            for d in host.input_devices()? {
                let n = d
                    .description()
                    .map(|x| x.name().to_string())
                    .unwrap_or_else(|_| d.id().map(|id| id.to_string()).unwrap_or_default());
                if n == name {
                    found = Some(d);
                    break;
                }
            }
            found.ok_or_else(|| anyhow::anyhow!("input device not found: {name}"))?
        }
        None => host
            .default_input_device()
            .ok_or_else(|| anyhow::anyhow!("no input device"))?,
    };
    let supported = device.default_input_config()?;
    //let name = device
    //    .description()
    //    .map(|d| d.name().to_string())
    //    .unwrap_or_else(|_| "<unknown>".to_string());
    //println!("input: {name} ({supported:?})");

    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let (tx, rx) = mpsc::channel();
    let channels = config.channels as usize;

    let stream = match format {
        SampleFormat::F32 => build_stream_with_sample_type::<f32>(&device, config, tx)?,
        SampleFormat::I16 => build_stream_with_sample_type::<i16>(&device, config, tx)?,
        SampleFormat::I32 => build_stream_with_sample_type::<i32>(&device, config, tx)?,
        other => anyhow::bail!("unsupported sample format {other}"),
    };
    stream.play()?;
    Ok((stream, rx, channels))
}

fn record(
    frame_tx: Sender<Vec<i16>>,
    cmd_rx: Receiver<RecorderCommand>,
    mut device_name: Option<String>,
) -> anyhow::Result<()> {
    let (mut _stream, mut rx, mut channels) = open_input_stream(device_name.as_deref())?;

    const FRAME: usize = 960; // 20 ms at 48 kHz, mono
    let mut pending: Vec<i16> = Vec::new();

    loop {
        match cmd_rx.try_recv() {
            Ok(RecorderCommand::SetDevice(name)) => {
                device_name = name;
                match open_input_stream(device_name.as_deref()) {
                    Ok((s, r, c)) => {
                        _stream = s;
                        rx = r;
                        channels = c;
                        pending.clear();
                    }
                    Err(e) => eprintln!("failed to switch input device: {e:#}"),
                }
            }
            Ok(RecorderCommand::Stop) | Err(TryRecvError::Disconnected) => return Ok(()),
            Err(TryRecvError::Empty) => {}
        }

        let samples = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(samples) => samples,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                eprintln!("audio input stream closed");
                thread::sleep(Duration::from_millis(200));
                match open_input_stream(device_name.as_deref()) {
                    Ok((s, r, c)) => {
                        _stream = s;
                        rx = r;
                        channels = c;
                        pending.clear();
                        continue;
                    }
                    Err(e) => anyhow::bail!("audio input stream closed: {e:#}"),
                }
            }
        };

        pending.extend(samples.chunks_exact(channels).map(|frame| {
            let sum: i32 = frame.iter().map(|&s| i32::from(s)).sum();
            (sum / frame.len() as i32) as i16
        }));

        while pending.len() >= FRAME {
            let frame: Vec<i16> = pending.drain(..FRAME).collect();
            if frame_tx.send(frame).is_err() {
                return Ok(());
            }
        }
    }
}

fn build_stream_with_sample_type<T>(
    device: &cpal::Device,
    config: StreamConfig,
    tx: mpsc::Sender<Vec<i16>>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    i16: FromSample<T>,
{
    // build a stream with the given sample type- what it says on the tin really
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let chunk = data.iter().map(|&s| i16::from_sample(s)).collect();
            let _ = tx.send(chunk);
        },
        |err| eprintln!("stream error: {err}"),
        None,
    )
}

const GAIN: f32 = 2.5;

pub fn send_audio(
    conn: &Connection,
    rx: &mpsc::Receiver<Vec<i16>>,
    enc: &mut Encoder,
    out: &mut [u8; 1030],
    e2ee: &E2EE,
    suppress_noise: std::sync::Arc<std::sync::atomic::AtomicBool>,
    denoise: &mut nnnoiseless::DenoiseState<'_>,
    seq: &mut u64,
) -> Result<(), anyhow::Error> {
    let mut pending: Vec<i16> = Vec::new();
    let mut denoise_buf = [0.0f32; 480];
    let mut denoise_out = [0.0f32; 480];

    for frame in rx.iter() {
        pending.extend(frame);
        while pending.len() >= 960 {
            let mut chunk = [0i16; 960];
            chunk.copy_from_slice(&pending[0..960]);
            pending.drain(..960);

            if suppress_noise.load(std::sync::atomic::Ordering::Relaxed) {
                for half in 0..2 {
                    for (j, sample) in denoise_buf.iter_mut().enumerate() {
                        *sample = chunk[half * 480 + j] as f32;
                    }
                    let _vad = denoise.process_frame(&mut denoise_out, &denoise_buf);
                    for (j, &v) in denoise_out.iter().enumerate() {
                        let vv = v.clamp(i16::MIN as f32, i16::MAX as f32);
                        chunk[half * 480 + j] = vv as i16;
                    }
                }
            }

            for s in chunk.iter_mut() {
                *s = (*s as f32 * GAIN).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            }

            let mut payload = seq.to_be_bytes().to_vec();
            let n = enc.encode(&chunk, out)?;

            payload.extend_from_slice(&out[..n]);

            let encrypted = e2ee.encrypt(payload)?;
            conn.send_datagram(encrypted)?;

            *seq += 1;
        }
    }

    Ok(())
}
