//! Run only via run.sh on a private X server. Each peer is a separate process:
//! in-process clipboard shortcuts do not measure native transfers.

use std::{
    collections::HashSet,
    env, fs,
    io::{self, BufRead, Cursor, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use clipboard_rs::{Clipboard as _, ClipboardWatcher as _, common::RustImage as _};
use clipkit::{Clipboard, ClipboardBatch, ClipboardWatcher, WatchEvent, WatchOptions};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

type Result<T> = clipboard_rs::Result<T>;

enum Client {
    Kit(Clipboard),
    Legacy(clipboard_rs::ClipboardContext),
    Arboard(arboard::Clipboard),
}

impl Client {
    fn new(name: &str) -> Result<Self> {
        Ok(match name {
            "clipkit" => Self::Kit(Clipboard::new()?),
            "clipboard-rs" => Self::Legacy(clipboard_rs::ClipboardContext::new()?),
            "arboard" => Self::Arboard(arboard::Clipboard::new()?),
            _ => return Err("unknown library".into()),
        })
    }

    fn write(&mut self, data: Vec<u8>, png: bool) -> Result<()> {
        if png {
            let pixels = || image::load_from_memory_with_format(&data, ImageFormat::Png);
            match self {
                Self::Kit(c) => c.write(&ClipboardBatch::new().validated_png(data)?)?,
                Self::Legacy(c) => {
                    c.set_image(clipboard_rs::RustImageData::from_dynamic_image(pixels()?))?
                }
                Self::Arboard(c) => {
                    let pixels = pixels()?;
                    c.set_image(arboard::ImageData {
                        width: pixels.width() as usize,
                        height: pixels.height() as usize,
                        bytes: pixels.into_rgba8().into_raw().into(),
                    })?;
                }
            }
        } else {
            let text = String::from_utf8(data)?;
            match self {
                Self::Kit(c) => c.write(&ClipboardBatch::new().text(text))?,
                Self::Legacy(c) => c.set_text(text)?,
                Self::Arboard(c) => c.set_text(text)?,
            }
        }
        Ok(())
    }

    fn read(&mut self, png: bool) -> Result<Vec<u8>> {
        Ok(if png {
            match self {
                Self::Kit(c) => c
                    .read(|a| a.read_image())?
                    .ok_or("missing image")?
                    .decode()?
                    .into_rgba8()
                    .into_raw(),
                Self::Legacy(c) => c.get_image()?.get_dynamic_image()?.into_rgba8().into_raw(),
                Self::Arboard(c) => c.get_image()?.bytes.into_owned(),
            }
        } else {
            match self {
                Self::Kit(c) => c.read(|a| a.read_text())?.ok_or("missing text")?,
                Self::Legacy(c) => c.get_text()?,
                Self::Arboard(c) => c.get_text()?,
            }
            .into_bytes()
        })
    }
}

fn fixture(kind: &str, writer: bool, seq: u8) -> Result<Vec<u8>> {
    match kind {
        "text" => Ok("clipboard 🌱 中文".as_bytes().to_vec()),
        "bulk" => Ok(vec![b'a'; 10 * 1024 * 1024]),
        "png" => {
            let mut img = RgbaImage::from_fn(3840, 2160, |x, y| {
                Rgba([x as u8, y as u8, (x ^ y) as u8, 255])
            });
            img.get_pixel_mut(0, 0)[0] = seq;
            if !writer {
                return Ok(img.into_raw());
            }
            let mut encoded = Cursor::new(Vec::new());
            DynamicImage::ImageRgba8(img).write_to(&mut encoded, ImageFormat::Png)?;
            Ok(encoded.into_inner())
        }
        _ => Err("unknown workload".into()),
    }
}

fn peer(lib: &str, kind: &str) -> Result<()> {
    let mut reader = Client::new(lib)?;
    let expected = fixture(kind, false, 0)?;
    println!("ready");
    for line in io::stdin().lock().lines() {
        let seq = line?.parse::<u8>()?;
        let start = Instant::now();
        let data = reader.read(kind == "png")?;
        let elapsed = start.elapsed();
        if data.first() != Some(&seq) || data[1..] != expected[1..] {
            return Err("stale or corrupt clipboard payload".into());
        }
        println!("{}", elapsed.as_nanos());
    }
    Ok(())
}

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self(Some(child))
    }

    fn child_mut(&mut self) -> &mut Child {
        self.0.as_mut().expect("child already waited")
    }

    fn wait(mut self) -> io::Result<std::process::ExitStatus> {
        self.0.take().expect("child already waited").wait()
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn proc_stat_ticks(stat: &str) -> u64 {
    let Some(comm_end) = stat.rfind(')') else {
        return 0;
    };
    stat[comm_end + 1..]
        .split_whitespace()
        .skip(11)
        .take(2)
        .filter_map(|v| v.parse::<u64>().ok())
        .sum()
}

fn transfers(lib: &str, kind: &str, samples: usize) -> Result<()> {
    let mut writer = Client::new(lib)?;
    if samples == 0 {
        return Err("at least one sample required".into());
    }
    let first = fixture(kind, true, b'A')?;
    let second = (kind == "png")
        .then(|| fixture(kind, true, b'B'))
        .transpose()?;
    let mut child = ChildGuard::new(
        Command::new(env::current_exe()?)
            .args([lib, kind, "read"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut tx = child.child_mut().stdin.take().ok_or("stdin")?;
    let mut rx = io::BufReader::new(child.child_mut().stdout.take().ok_or("stdout")?).lines();
    let mut reply = || rx.next().ok_or("reader exited");
    if reply()?? != "ready" {
        return Err("reader did not become ready".into());
    }
    let mut reads = Vec::new();
    let mut writes = Vec::new();
    for i in 0..=samples {
        let seq = b'A' + (i % 2) as u8;
        let mut input = if seq == b'B' {
            second.as_ref().unwrap_or(&first)
        } else {
            &first
        }
        .clone();
        if kind != "png" {
            input[0] = seq;
        }
        let start = Instant::now();
        writer.write(input, kind == "png")?;
        let write = start.elapsed().as_nanos();
        writeln!(tx, "{seq}")?;
        let read = reply()??.parse::<u128>()?;
        if i > 0 {
            writes.push(write);
            reads.push(read);
        }
    }
    drop(tx);
    if !child.wait()?.success() {
        return Err("reader failed".into());
    }
    writes.sort_unstable();
    reads.sort_unstable();
    let status = fs::read_to_string("/proc/self/status")?;
    let peak = status
        .lines()
        .find(|l| l.starts_with("VmHWM:"))
        .ok_or("no VmHWM")?;
    println!(
        "{lib} {kind} n={samples} write_median_us={} read_median_us={} writer_{peak}",
        writes[samples / 2] / 1000,
        reads[samples / 2] / 1000
    );
    Ok(())
}

struct Handler(clipboard_rs::ClipboardContext, mpsc::Sender<String>);
impl clipboard_rs::ClipboardHandler for Handler {
    fn on_clipboard_change(&mut self) {
        if let Ok(text) = self.0.get_text() {
            let _ = self.1.send(text);
        }
    }
}

// A scheduler proxy for idle wakeups, not a count of hardware interrupts.
// Exclude the main thread, which sleeps to time the measurement.
fn voluntary_switches() -> Result<u64> {
    let mut switches = 0;
    for task in fs::read_dir("/proc/self/task")? {
        let task = task?;
        if task.file_name().to_string_lossy() == std::process::id().to_string() {
            continue;
        }
        let status = fs::read_to_string(task.path().join("status"))?;
        switches += status
            .lines()
            .find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"))
            .ok_or("no context switch statistics")?
            .trim()
            .parse::<u64>()?;
    }
    Ok(switches)
}

fn watch(lib: &str) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    let (stop, thread): (Box<dyn FnOnce()>, thread::JoinHandle<Result<()>>) = match lib {
        "clipkit" => {
            let watcher = ClipboardWatcher::new(WatchOptions::default())?;
            let stop = watcher.shutdown_handle();
            (
                Box::new(move || stop.stop()),
                thread::spawn(move || {
                    watcher.run(|event| {
                        if let WatchEvent::Changed(change) = event
                            && let Ok(Some(text)) = change.read(|a| a.read_text())
                        {
                            let _ = tx.send(text);
                        }
                    })?;
                    Ok(())
                }),
            )
        }
        "clipboard-rs" => {
            let mut watcher = clipboard_rs::ClipboardWatcherContext::new()?;
            watcher.add_handler(Handler(clipboard_rs::ClipboardContext::new()?, tx));
            let stop = watcher.get_shutdown_channel();
            (
                Box::new(move || drop(stop)),
                thread::spawn(move || {
                    watcher.start_watch();
                    Ok(())
                }),
            )
        }
        _ => return Err("no watcher adapter".into()),
    };
    let mut writer = Clipboard::new()?;
    thread::sleep(Duration::from_millis(600));
    let switches = voluntary_switches()?;
    let idle = fs::read_to_string("/proc/self/stat")?;
    thread::sleep(Duration::from_secs(3));
    let end = fs::read_to_string("/proc/self/stat")?;
    let delta = voluntary_switches()?.saturating_sub(switches);
    for n in 0..12 {
        writer.write(&ClipboardBatch::new().text(format!("sample-{n}")))?;
        thread::sleep(Duration::from_millis(100));
    }
    thread::sleep(Duration::from_millis(650));
    stop();
    thread.join().map_err(|_| "watcher panic")??;
    let unique: HashSet<_> = rx.try_iter().collect();
    let count = (0..12)
        .filter(|n| unique.contains(&format!("sample-{n}")))
        .count();
    println!(
        "{lib} watch unique={count}/12 idle_ticks_3s={} worker_switches_3s={delta}",
        proc_stat_ticks(&end).saturating_sub(proc_stat_ticks(&idle))
    );
    Ok(())
}

fn main() -> Result<()> {
    if env::var("CLIPKIT_BENCH_DESKTOP").as_deref() != Ok("private-xvfb")
        || env::var_os("WAYLAND_DISPLAY").is_some()
        || !cfg!(target_os = "linux")
    {
        return Err("requires an isolated Linux Xvfb server".into());
    }
    let args: Vec<_> = env::args().collect();
    let [_, lib, kind, action] = args.as_slice() else {
        return Err("library workload samples".into());
    };
    match (kind.as_str(), action.as_str()) {
        ("watch", _) => watch(lib),
        (_, "read") => peer(lib, kind),
        _ => transfers(lib, kind, action.parse()?),
    }
}
