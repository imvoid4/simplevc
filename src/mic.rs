// mic.rs

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use opus::Encoder;

use wtransport::Connection;

use crate::e2ee::E2EE;

pub struct Recorder {
    stop_tx: Sender<()>,
    thread: JoinHandle<anyhow::Result<()>>,
}

impl Recorder {
    pub fn start(frame_tx: Sender<Vec<i16>>) -> Self {
        let (stop_tx, stop_rx) = mpsc::channel();
        let thread = thread::spawn(move || record(frame_tx, stop_rx));
        Self { stop_tx, thread }
    }

    pub fn stop(self) -> anyhow::Result<()> {
        let _ = self.stop_tx.send(());
        self.thread
            .join()
            .map_err(|_| anyhow::anyhow!("recorder thread panicked"))?
    }
}

fn record(frame_tx: Sender<Vec<i16>>, stop_rx: Receiver<()>) -> anyhow::Result<()> {
    // create an input device
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(|| anyhow::anyhow!("no input device"))?;
    let supported = device.default_input_config()?;
    println!("{supported:?}");

    // set up sampling
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let (tx, rx) = mpsc::channel();
    let channels = config.channels as usize;

    // build a stream with the supported sample format
    let stream = match format {
        SampleFormat::F32 => build_stream_with_sample_type::<f32>(&device, config, tx)?,
        SampleFormat::I16 => build_stream_with_sample_type::<i16>(&device, config, tx)?,
        SampleFormat::I32 => build_stream_with_sample_type::<i32>(&device, config, tx)?,
        other => anyhow::bail!("unsupported sample format {other}"),
    };

    // needed for recording too
    stream.play()?;

    const FRAME: usize = 960; // 20 ms at 48 kHz, mono
    let mut pending: Vec<i16> = Vec::new();

    while matches!(stop_rx.try_recv(), Err(TryRecvError::Empty)) {
        // recieve samples from rx
        let samples = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(samples) => samples,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("audio stream closed"),
        };

        pending.extend(samples.chunks_exact(channels).map(|frame| {
            let sum: i32 = frame.iter().map(|&s| i32::from(s)).sum();
            (sum / frame.len() as i32) as i16
        }));

        while pending.len() >= FRAME {
            // get pending frames and send it
            let frame: Vec<i16> = pending.drain(..FRAME).collect();
            if frame_tx.send(frame).is_err() {
                return Ok(()); // nobody is listening any more
            }
        }
    }

    Ok(())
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

pub fn send_audio(
    conn: &Connection,
    rx: &mpsc::Receiver<Vec<i16>>,
    enc: &mut Encoder,
    out: &mut [u8; 1030],
    e2ee: &E2EE,
) -> Result<(), anyhow::Error> {
    let mut pending: Vec<i16> = Vec::new();

    for frame in rx.iter() {
        pending.extend(frame);
        while pending.len() >= 960 {
            let n = enc.encode(&pending[0..960], out)?;
            let encrypted = e2ee.encrypt(&out[0..n])?;
            conn.send_datagram(encrypted)?;
            pending.drain(..960);
        }
    }

    Ok(())
}
