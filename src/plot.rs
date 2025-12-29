use anyhow::{bail, Context, Result};
use clap::Parser;
use egui_plot::{Line, Plot, PlotPoints};
use std::{
    collections::VecDeque, io::Read, sync::{
        Arc, atomic::{AtomicBool, AtomicU16, Ordering}, mpsc
    }, thread, time::{Duration, Instant}
};

use rp2350_wave_viewer::{estimate_phase, unpack_3bytes_to_2x12bits};

const WINDOW: usize = 5_000;
const FOLDS: usize = 1;
const DECIMATION: u16 = 1000;

#[derive(Parser, Debug)]
#[command(author, version, about)]
struct Args {
    #[arg(long)]
    port: String,

    #[arg(long, default_value_t = 115200)]
    baud: u32,

    #[arg(long, default_value_t = 4096)]
    window: usize,
}

fn main() -> Result<()> {
    let args = Args::parse();

    let ports = serialport::available_ports().context("serialport::available_ports failed")?;
    let exists = ports.iter().any(|p| p.port_name == args.port);
    if !exists {
        let names: Vec<_> = ports.into_iter().map(|p| p.port_name).collect();
        bail!(
            "Port Not Found: {}\nAvailable: {:?}",
            args.port,
            names
        );
    }

    let (tx, rx) = mpsc::channel::<Vec<u16>>();
    let stop = Arc::new(AtomicBool::new(false));
    let paused = Arc::new(AtomicBool::new(true));
    let decimation = Arc::new(AtomicU16::new(DECIMATION));

    let stop2 = stop.clone();
    let paused2 = paused.clone();
    let decimation2 = decimation.clone();

    let port_name = args.port.clone();
    let baud = args.baud;

    thread::spawn(move || {
        if let Err(e) = reader_thread(&port_name, baud, tx, stop2, paused2, decimation2) {
            eprintln!("[reader] error: {e:?}");
        }
    });
    
    let native_options = eframe::NativeOptions::default();
    let app = ViewerApp::new(rx, stop, paused, decimation);
    eframe::run_native(
        "RP2350 ADC Viewer", 
        native_options, 
        Box::new(|_cc| Ok(Box::new(app)))
    ).expect("eframe::run_native failed");

    Ok(())
}

fn reader_thread(
    port_name: &str,
    baud: u32,
    tx: mpsc::Sender<Vec<u16>>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    decimation: Arc<AtomicU16>
) -> Result<()> {
    let mut port = serialport::new(port_name, baud)
        .timeout(Duration::from_millis(10))
        .open()
        .with_context(|| format!("failed to open port {port_name}"))?;

    let _ = port.clear(serialport::ClearBuffer::Input);

    let mut raw = [0u8; 32 * 1024];
    let mut buf: VecDeque<u8> = VecDeque::with_capacity(256 * 1024);
    let mut out: Vec<u16> = Vec::with_capacity(16_384);
    let mut last_flush = Instant::now();

    let mut decimation_count: u16 = 0;

    let mut phase: Option<usize> = None;

    while !stop.load(Ordering::Relaxed) {
        if paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
        }
        match port.read(&mut raw) {
            Ok(n) if n > 0 => buf.extend(&raw[..n]),
            _ => {}
        }

        if phase.is_none() {
            if let Some(p) = estimate_phase(&buf) {
                phase = Some(p);
                for _ in 0..p {
                    buf.pop_front();
                }
            } else {
                continue;
            }
        }

        while buf.len() >= 3 {
            let b0 = buf.pop_front().unwrap();
            let b1 = buf.pop_front().unwrap();
            let b2 = buf.pop_front().unwrap();

            let (s0, s1) = unpack_3bytes_to_2x12bits(b0, b1, b2);

            for v in [s0, s1] {
                if decimation_count >= decimation.load(Ordering::Relaxed) {
                    decimation_count = 0;
                    out.push(v);
                } else {
                    decimation_count += 1;
                }
            }
        }

        if out.len() >= 8192 || last_flush.elapsed() >= Duration::from_millis(8) {
            if !out.is_empty() {
                if tx.send(std::mem::take(&mut out)).is_err() {
                    out.clear();
                }
                last_flush = Instant::now();
            }
        }
    }

    Ok(())
}

struct ViewerApp {
    rx: mpsc::Receiver<Vec<u16>>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    samples: VecDeque<u16>,

    plot_work: Vec<Vec<[f64; 2]>>,
    plot_send: Vec<Vec<[f64; 2]>>,

    window: usize,
    folds: usize,
    decimation: Arc<AtomicU16>,
    decimation_gui: u16,

    y_min: f32,
    y_max: f32,
    auto_scale: bool,
}

impl ViewerApp {
    fn new(rx: mpsc::Receiver<Vec<u16>>, stop: Arc<AtomicBool>, paused: Arc<AtomicBool>, decimation: Arc<AtomicU16>) -> Self {
        let size = WINDOW * FOLDS;
        let decimation_gui = decimation.load(Ordering::Relaxed);
        Self {
            rx, stop, paused, samples: VecDeque::with_capacity(size),
            plot_work: vec![(0..WINDOW).map(|i| [i as f64, 0.0]).collect::<Vec<[f64; 2]>>(); FOLDS],
            plot_send: vec![vec![[0.0; 2]; WINDOW]; FOLDS],
            window: WINDOW, folds: FOLDS, decimation, decimation_gui,
            y_min: 0.0, y_max: 4095.0, auto_scale: false,
        }
    }
    fn trim(&mut self) -> usize {
        let size = self.window * self.folds;
        while self.samples.len() > size {
            self.samples.pop_front();
        }
        size
    }
    fn ensure_plot_buffers(&mut self) {
        if self.plot_work.len() != self.folds {
            self.plot_work.clear();
            self.plot_send.clear();
            self.plot_work = vec![(0..self.window).map(|i| [i as f64, 0.0]).collect::<Vec<[f64; 2]>>(); self.folds];
            self.plot_send = vec![vec![[0.0; 2]; self.window]; self.folds];
            return;
        }

        if self.plot_work[0].len() != self.window {
            for fi in 0..self.folds {
                self.plot_work[fi] = (0..self.window).map(|i| [i as f64, 0.0]).collect::<Vec<[f64; 2]>>();
                self.plot_send[fi] = vec![[0.0; 2]; self.window];
            }
        }
    }
    fn push_samples(&mut self, chunk: &[u16]) {
        let size = self.trim();
        for &v in chunk {
            if self.samples.len() >= size {
                self.samples.pop_front();
            }
            self.samples.push_back(v);
        }

        if self.auto_scale && !self.samples.is_empty() {
            let mut mn = u16::MAX;
            let mut mx = 0u16;
            for &v in &self.samples {
                mn = mn.min(v);
                mx = mx.max(v);
            }

            let pad = 8.0;
            self.y_min = (mn as f32 - pad).max(0.0);
            self.y_max = (mx as f32 + pad).min(4095.0);
            if (self.y_max - self.y_min) < 1.0 {
                self.y_max = self.y_min + 1.0;
            }
        }
    }
}

impl eframe::App for ViewerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let is_paused = self.paused.load(Ordering::Relaxed);

        let mut got_data = false;
        if !is_paused {
            while let Ok(chunk) = self.rx.try_recv() {
                self.push_samples(&chunk);
                got_data = true;
            }
        } else {
            while let Ok(_chunk) = self.rx.try_recv() {}
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.auto_scale, "auto scale");
                if !self.auto_scale {
                    ui.add(egui::DragValue::new(&mut self.y_min).speed(1.0).prefix("y_min "));
                    ui.add(egui::DragValue::new(&mut self.y_max).speed(1.0).prefix("y_max "));
                }

                ui.separator();

                let is_paused = self.paused.load(Ordering::Relaxed);
                let label = if is_paused { "▶ Start" } else { "⏸ Stop" };

                if ui.button(label).clicked() {
                    self.paused.store(!is_paused, Ordering::Relaxed);
                }
                if ui.button("clear").clicked() {
                    self.samples.clear();
                }
            });
        });

        self.ensure_plot_buffers();

        for (i, &v) in self.samples.iter().enumerate() {
            let fi = i / self.window;
            if fi >= self.folds { break; }
            let wi = i % self.window;
            self.plot_work[fi][wi][1] = v as f64;
        }

        for fi in 0..self.folds {
            self.plot_send[fi].clear();
            self.plot_send[fi].extend_from_slice(&self.plot_work[fi]);
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.samples.len() == 0 {
                ui.label("waiting for data...");
            } else {
                Plot::new("adc_plot")
                    .allow_drag(false)
                    .allow_zoom(false)
                    .allow_scroll(false)
                    .show_x(false)
                    .show_y(false)
                    .include_y(self.y_min as f64)
                    .include_y(self.y_max as f64)
                    .show(ui, |plot_ui| {
                        for fi in 0..self.folds {
                            let points_vec = std::mem::take(&mut self.plot_send[fi]);
                            let line = Line::new(format!("{fi}"), PlotPoints::from(points_vec));
                            plot_ui.line(line);
                        }
                    });
            }
        });

        for fi in 0..self.folds {
            let capacity = self.plot_send[fi].capacity();
            if capacity < self.window {
                self.plot_send[fi].reserve(self.window - capacity);
            }
        }

        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "window: {}, folds: {}",
                    self.window, self.folds
                ));

                ui.separator();

                ui.add(egui::DragValue::new(&mut self.window).speed(1.0).range(1000..=WINDOW).clamp_existing_to_range(true).prefix("window "));
                ui.add(egui::DragValue::new(&mut self.folds).speed(1.0).range(1..=20).clamp_existing_to_range(true).prefix("folds "));

                let resp = ui.add(
                    egui::DragValue::new(&mut self.decimation_gui)
                        .speed(1.0).range(0..=4095).clamp_existing_to_range(true)
                );

                if resp.changed() {
                    self.decimation.store(self.decimation_gui, Ordering::Relaxed);
                }
            });
        });

        if !is_paused {
            if got_data {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop.store(true, Ordering::Relaxed);
    }
}