#[path = "../../src/backend_alsa.rs"]
mod backend_alsa;
#[allow(dead_code, reason = "the standalone guest uses AudioSink without creating the application's null sink")]
#[path = "../../src/sink.rs"]
mod sink;
#[path = "../../src/underrun.rs"]
mod underrun;

use backend_alsa::AlsaSink;
use sink::AudioSink;
use std::io;
use std::thread;
use std::time::Duration;

const DEVICE: &str = "pcmC0D0p";
const PERIOD: usize = 960;

fn delay(ms: u64) {
    thread::sleep(Duration::from_millis(ms));
}

fn signal(first: usize, frames: usize) -> Vec<f32> {
    (first..first + frames)
        .flat_map(|i| {
            let left = 4096 + (i % 8192) as i16;
            let right = -4096 - ((i * 13) % 8192) as i16;
            [left as f32 / 32768.0, right as f32 / 32768.0]
        })
        .collect()
}

fn pause(sink: &mut AlsaSink) -> Result<(), String> {
    sink.write(&signal(0, 12 * PERIOD))?;
    sink.pause()?;
    delay(100);
    let queued = sink.queued_frames();
    assert!(queued > 0, "pause preserves pending PCM frames");
    delay(220);
    assert_eq!(sink.queued_frames(), queued, "pause freezes the kernel queue");
    sink.resume()?;
    sink.write(&signal(12 * PERIOD, 4 * PERIOD + 317))?;
    sink.finish()?;
    Ok(())
}

fn seek(sink: &mut AlsaSink) -> Result<(), String> {
    sink.write(&signal(0, 6 * PERIOD))?;
    sink.finish()?;
    delay(90);
    sink.flush()?;
    sink.write(&[0.75; (PERIOD - 1) * 2])?;
    sink.flush()?;
    sink.write(&signal(20 * PERIOD, 4 * PERIOD + 317))?;
    sink.finish()?;
    Ok(())
}

unsafe extern "C" {
    #[link_name = "signal"]
    unsafe fn install_handler(signal: i32, handler: extern "C" fn(i32)) -> usize;
    unsafe fn siginterrupt(signal: i32, interrupt: i32) -> i32;
    safe fn pthread_self() -> usize;
    unsafe fn pthread_kill(thread: usize, signal: i32) -> i32;
}

extern "C" fn interrupt_write(_: i32) {}

fn short_write(sink: &mut AlsaSink) -> Result<(), String> {
    const SIGUSR1: i32 = 10;
    // SAFETY: the handler does no work and SIGUSR1 is reserved by this test process.
    let previous = unsafe { install_handler(SIGUSR1, interrupt_write) };
    assert_ne!(previous, usize::MAX, "install SIGUSR1 handler");
    // SAFETY: SIGUSR1 has a handler and this process owns its signal disposition.
    let status = unsafe { siginterrupt(SIGUSR1, 1) };
    assert_eq!(status, 0, "disable syscall restart for SIGUSR1");
    let writer = pthread_self();
    thread::scope(|scope| {
        let interrupts = scope.spawn(move || {
            delay(35);
            for _ in 0..4 {
                // SAFETY: the writer lives until the scope joins this thread.
                let status = unsafe { pthread_kill(writer, SIGUSR1) };
                assert_eq!(status, 0, "interrupt the PCM write");
                delay(25);
            }
        });
        let result = sink.write(&signal(0, 36 * PERIOD + 317));
        interrupts.join().unwrap();
        result
    })?;
    sink.finish()?;
    Ok(())
}

fn underrun(sink: &mut AlsaSink) -> Result<(), String> {
    sink.write(&signal(0, 8 * PERIOD))?;
    delay(450);
    sink.write(&signal(12 * PERIOD, 4 * PERIOD + 317))?;
    assert_eq!(sink.underruns(), 1, "one underrun recovered");
    sink.finish()?;
    Ok(())
}

fn device_loss(mut sink: AlsaSink) -> Result<(), String> {
    sink.write(&signal(0, 12 * PERIOD))?;
    assert!(sink.queued_frames() > 0, "disconnect with a live playback queue");
    let (write, flush, queued) = thread::scope(move |scope| {
        let remove = scope.spawn(|| -> io::Result<()> {
            let drivers = std::path::Path::new("/sys/bus/virtio/drivers/virtio_snd");
            let id = drivers.read_dir()?.filter_map(Result::ok)
                .map(|entry| entry.file_name())
                .find(|name| name.as_encoded_bytes().starts_with(b"virtio"))
                .ok_or_else(|| io::Error::other("no virtio-snd device to unbind"))?;
            std::fs::write(drivers.join("unbind"), id.as_encoded_bytes())
        });
        for _ in 0..200 {
            if !std::path::Path::new("/dev/snd/pcmC0D0p").exists() {
                break;
            }
            delay(10);
        }
        let write = sink.write(&signal(30 * PERIOD, PERIOD));
        let flush = sink.flush();
        let queued = sink.queued_frames();
        drop(sink);
        remove.join().unwrap().unwrap();
        (write, flush, queued)
    });
    for result in [write, flush] {
        let failure = result.unwrap_err();
        assert!(failure.contains("playback device disconnected"), "{failure}");
    }
    assert_eq!(queued, 0, "a disconnected device has no playable queue");
    Ok(())
}

fn main() -> Result<(), String> {
    let operation = std::env::args().nth(1).ok_or("missing PCM scenario")?;
    let channels = if operation == "baseline" { 6 } else { 2 };
    let rate = if operation == "baseline" { 12_345 } else { 48_000 };
    let mut sink = AlsaSink::open(DEVICE, channels, rate)?;
    assert_eq!(sink.channels(), 2);
    assert_eq!(sink.rate(), 48_000);
    assert_eq!(sink.backend_name(), "alsa");
    match operation.as_str() {
        "baseline" => {
            sink.write(&signal(0, 12 * PERIOD + 317))?;
            sink.finish()?;
        }
        "pause" => pause(&mut sink)?,
        "seek" => seek(&mut sink)?,
        "short-write" => short_write(&mut sink)?,
        "underrun" => underrun(&mut sink)?,
        "device-loss" => device_loss(sink)?,
        _ => return Err(format!("unknown PCM scenario {operation}")),
    }
    println!("PCM_GUEST_PASS {operation}");
    Ok(())
}
