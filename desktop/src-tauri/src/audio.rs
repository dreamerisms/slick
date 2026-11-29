//! The audio contract every scene reads, ported from the Android engine:
//! three band energies (kick, snare, hat) from biquad filters measured every 256 samples.
//! The page reads once per frame and gets the loudest value since its last read,
//! so short transients are never lost between frames.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Peaks {
    peak: [f32; 3],
    seq: u64,
    frames: u32,
    rate_start: Option<Instant>,
    last_push: Option<Instant>,
    hz: f32,
}

pub struct Engine {
    peaks: Mutex<Peaks>,
    /// "phone" for a loopback of an output, "capture" for an input, "off" when idle.
    /// The page uses the Android route names so every scene works unchanged.
    route: Mutex<String>,
    current: Mutex<(String, String)>, // (kind, device name) of the running stream
    stop_tx: Mutex<Option<mpsc::Sender<()>>>,
}

impl Engine {
    pub fn new() -> Arc<Self> {
        Arc::new(Engine {
            peaks: Mutex::new(Peaks::default()),
            route: Mutex::new("off".into()),
            current: Mutex::new((String::new(), String::new())),
            stop_tx: Mutex::new(None),
        })
    }

    fn push(&self, e: [f32; 3]) {
        let now = Instant::now();
        let mut p = self.peaks.lock().unwrap();
        for i in 0..3 {
            p.peak[i] = p.peak[i].max(e[i]);
        }
        p.seq += 1;
        p.frames += 1;
        let start = *p.rate_start.get_or_insert(now);
        let el = now.duration_since(start);
        if el >= Duration::from_secs(1) {
            p.hz = p.frames as f32 / el.as_secs_f32();
            p.frames = 0;
            p.rate_start = Some(now);
        }
        p.last_push = Some(now);
    }

    /// "seq,kick,snare,hat,updatesPerSecond,route"
    pub fn read(&self) -> String {
        let route = self.route.lock().unwrap().clone();
        let mut p = self.peaks.lock().unwrap();
        if p.last_push.map_or(true, |t| t.elapsed() > Duration::from_secs(1)) {
            p.hz = 0.0;
        }
        let s = format!("{},{},{},{},{},{}", p.seq, p.peak[0], p.peak[1], p.peak[2], p.hz, route);
        p.peak = [0.0; 3];
        s
    }

    pub fn current(&self, kind: &str) -> String {
        let c = self.current.lock().unwrap();
        if c.0 == kind { c.1.clone() } else { String::new() }
    }

    pub fn stop(&self) {
        if let Some(tx) = self.stop_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        *self.route.lock().unwrap() = "off".into();
        *self.current.lock().unwrap() = (String::new(), String::new());
    }

    /// target: "vis" (default output, loopback), "cap" (default input),
    /// or "dev:out:<name>" / "dev:in:<name>" for a specific device.
    pub fn start(self: &Arc<Self>, target: &str) -> Result<String, String> {
        let host = cpal::default_host();
        let (kind, name) = if let Some(rest) = target.strip_prefix("dev:") {
            let (k, n) = rest.split_once(':').ok_or("bad device id")?;
            (k.to_string(), n.to_string())
        } else if target == "cap" {
            ("in".to_string(), String::new())
        } else {
            ("out".to_string(), String::new())
        };
        let device = find_device(&host, &kind, &name).ok_or_else(|| {
            if kind == "in" { "No input device found. Plug in a mic or line in." } else { "No output device found." }.to_string()
        })?;
        let dev_name = device.name().unwrap_or_else(|_| "Unknown device".into());
        // Already running on this exact device: keep it, no gap when a scene reloads.
        {
            let c = self.current.lock().unwrap();
            if c.0 == kind && c.1 == dev_name && self.stop_tx.lock().unwrap().is_some() {
                return Ok(running_msg(&kind, &dev_name));
            }
        }
        self.stop();
        let (tx, rx) = mpsc::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let me = Arc::clone(self);
        let k2 = kind.clone();
        // cpal streams are not Send everywhere, so each one lives on its own thread until stopped.
        thread::Builder::new()
            .name("slick-audio".into())
            .spawn(move || {
                match build_stream(&device, &k2, Arc::clone(&me)) {
                    Ok(stream) => {
                        if let Err(e) = stream.play() {
                            let _ = ready_tx.send(Err(e.to_string()));
                            return;
                        }
                        let _ = ready_tx.send(Ok(()));
                        let _ = rx.recv();
                        drop(stream);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(4)) {
            Ok(Ok(())) => {
                *self.stop_tx.lock().unwrap() = Some(tx);
                *self.route.lock().unwrap() = if kind == "in" { "capture".into() } else { "phone".into() };
                *self.current.lock().unwrap() = (kind.clone(), dev_name.clone());
                Ok(running_msg(&kind, &dev_name))
            }
            Ok(Err(e)) => Err(format!("Could not open {dev_name}: {e}")),
            Err(_) => Err(format!("{dev_name} did not respond.")),
        }
    }
}

fn running_msg(kind: &str, name: &str) -> String {
    if kind == "in" { format!("Listening to {name}.") } else { format!("Listening to everything playing on {name}.") }
}

fn find_device(host: &cpal::Host, kind: &str, name: &str) -> Option<cpal::Device> {
    if name.is_empty() {
        return if kind == "in" { host.default_input_device() } else { host.default_output_device() };
    }
    let mut it: Box<dyn Iterator<Item = cpal::Device>> = if kind == "in" {
        Box::new(host.input_devices().ok()?)
    } else {
        Box::new(host.output_devices().ok()?)
    };
    it.find(|d| d.name().map(|n| n == name).unwrap_or(false))
}

/// Every device the user can pick: outputs (heard through loopback) and inputs.
pub fn devices(engine: &Engine) -> serde_json::Value {
    let host = cpal::default_host();
    let def_out = host.default_output_device().and_then(|d| d.name().ok()).unwrap_or_default();
    let def_in = host.default_input_device().and_then(|d| d.name().ok()).unwrap_or_default();
    let mut list = vec![];
    if let Ok(outs) = host.output_devices() {
        for d in outs {
            if let Ok(n) = d.name() {
                list.push(serde_json::json!({"kind":"out","name":n,"default":n==def_out}));
            }
        }
    }
    if let Ok(ins) = host.input_devices() {
        for d in ins {
            if let Ok(n) = d.name() {
                list.push(serde_json::json!({"kind":"in","name":n,"default":n==def_in}));
            }
        }
    }
    serde_json::json!({"list":list,"out":engine.current("out"),"in":engine.current("in")})
}

fn build_stream(device: &cpal::Device, kind: &str, engine: Arc<Engine>) -> Result<cpal::Stream, String> {
    // On Windows (WASAPI), opening an *input* stream on an *output* device records what it plays (loopback).
    let cfg = if kind == "in" { device.default_input_config() } else { device.default_output_config() }.map_err(|e| e.to_string())?;
    let fs = cfg.sample_rate().0 as f32;
    let ch = cfg.channels() as usize;
    let fmt = cfg.sample_format();
    let config: cpal::StreamConfig = cfg.into();
    let mut dsp = Dsp::new(fs);
    let err = |e| eprintln!("audio stream error: {e}");
    macro_rules! stream {
        ($t:ty, $conv:expr) => {
            device.build_input_stream(
                &config,
                move |data: &[$t], _: &cpal::InputCallbackInfo| {
                    for frame in data.chunks(ch) {
                        let mut x = 0.0f32;
                        for s in frame {
                            x += $conv(*s);
                        }
                        if let Some(e) = dsp.process(x / ch as f32) {
                            engine.push(e);
                        }
                    }
                },
                err,
                None,
            )
        };
    }
    let s = match fmt {
        cpal::SampleFormat::F32 => stream!(f32, |v: f32| v),
        cpal::SampleFormat::I16 => stream!(i16, |v: i16| v as f32 / 32768.0),
        cpal::SampleFormat::I32 => stream!(i32, |v: i32| v as f32 / 2147483648.0),
        cpal::SampleFormat::U16 => stream!(u16, |v: u16| (v as f32 - 32768.0) / 32768.0),
        other => return Err(format!("unsupported sample format {other:?}")),
    };
    s.map_err(|e| e.to_string())
}

/// Three filters measured every 256 samples (about 5 ms), same as the phone's capture route.
struct Dsp {
    kick: Biquad,
    snare: Biquad,
    hat: Biquad,
    acc: [f32; 3],
    n: usize,
}

impl Dsp {
    fn new(fs: f32) -> Self {
        Dsp { kick: Biquad::new(140.0, 0.707, fs, 0), snare: Biquad::new(660.0, 0.45, fs, 2), hat: Biquad::new(3300.0, 0.707, fs, 1), acc: [0.0; 3], n: 0 }
    }
    fn process(&mut self, x: f32) -> Option<[f32; 3]> {
        let a = self.kick.process(x);
        let b = self.snare.process(x);
        let c = self.hat.process(x);
        self.acc[0] += a * a;
        self.acc[1] += b * b;
        self.acc[2] += c * c;
        self.n += 1;
        if self.n >= 256 {
            let n = self.n as f32;
            let e = [self.acc[0] / n, self.acc[1] / n, self.acc[2] / n];
            self.acc = [0.0; 3];
            self.n = 0;
            Some(e)
        } else {
            None
        }
    }
}

/// RBJ cookbook biquad, transposed direct form II. kind: 0 lowpass, 1 highpass, 2 bandpass (0 dB peak).
struct Biquad { b0: f32, b1: f32, b2: f32, a1: f32, a2: f32, z1: f32, z2: f32 }

impl Biquad {
    fn new(f0: f32, q: f32, fs: f32, kind: u8) -> Self {
        let w = 2.0 * std::f64::consts::PI * f0 as f64 / fs as f64;
        let alpha = w.sin() / (2.0 * q as f64);
        let c = w.cos();
        let a0 = 1.0 + alpha;
        let (b0, b1, b2) = match kind {
            0 => ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0),
            1 => ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0),
            _ => (alpha, 0.0, -alpha),
        };
        Biquad {
            b0: (b0 / a0) as f32, b1: (b1 / a0) as f32, b2: (b2 / a0) as f32,
            a1: (-2.0 * c / a0) as f32, a2: ((1.0 - alpha) / a0) as f32, z1: 0.0, z2: 0.0,
        }
    }
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}
