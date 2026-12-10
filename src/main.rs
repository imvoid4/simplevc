mod mic;

use mic::Recorder;

fn main() -> Result<(), anyhow::Error> {
    println!("Hello, world!");

    let (frame_tx, frame_rx) = std::sync::mpsc::channel();
    let recorder = Recorder::start(frame_tx);

    for frame in frame_rx.iter() {
        for sample in frame {
            println!("{}", sample);
        }
    }

    recorder.stop()
}
