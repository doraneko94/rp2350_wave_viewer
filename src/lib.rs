use anyhow::{bail, Context, Result};
use std::collections::VecDeque;
use std::io::Read;
use std::sync::{mpsc, Arc};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[inline(always)]
pub fn unpack_3bytes_to_2x12bits(b0: u8, b1: u8, b2: u8) -> (u16, u16) {
    let s0 = (b0 as u16) | (((b1 as u16) & 0x0F) << 8);
    let s1 = (((b1 as u16) >> 4) & 0x0F) | ((b2 as u16) << 4);
    (s0, s1)
}

/// Estimate phase (0/1/2) for 3-byte framing using smoothness heuristic.
/// Works well for non-white signals. For pure noise, it may be ambiguous.
pub fn estimate_phase(buf: &VecDeque<u8>) -> Option<usize> {
    if buf.len() < 3 * 512 + 2 {
        return None;
    }

    const PAIRS: usize = 512;
    let mut best_phase = 0usize;
    let mut best_score: u64 = u64::MAX;

    for phase in 0..3 {
        let mut i = phase;
        let mut prev: Option<u16> = None;
        let mut score: u64 = 0;

        for _ in 0..PAIRS {
            let b0 = buf[i];
            let b1 = buf[i + 1];
            let b2 = buf[i + 2];
            let (s0, s1) = unpack_3bytes_to_2x12bits(b0, b1, b2);

            if let Some(p) = prev {
                score += (s0 as i32 - p as i32).abs() as u64;
            }
            score += (s1 as i32 - s0 as i32).abs() as u64;
            prev = Some(s1);

            i += 3;
        }

        if score < best_score {
            best_score = score;
            best_phase = phase;
        }
    }

    Some(best_phase)
}

/// Check that serial port exists (nice error)
pub fn ensure_port_exists(port: &str) -> Result<()> {
    let ports = serialport::available_ports().context("serialport::available_ports failed")?;
    let exists = ports.iter().any(|p| p.port_name == port);
    if !exists {
        let names: Vec<_> = ports.into_iter().map(|p| p.port_name).collect();
        bail!("Port Not Found: {}\nAvailable: {:?}", port, names);
    }
    Ok(())
}

/// Spawn a reader thread that:
/// - reads CDC bytes
/// - aligns 3-byte phase (0/1/2)
/// - decodes 12-bit samples to u16
/// - applies decimation (0 => keep all)
/// - flushes Vec<u16> chunks via mpsc
///
/// Returns: (rx, stop, paused, decimation)
pub fn spawn_packed_reader(
    port_name: String,
    baud: u32,
    flush_len: usize,
    flush_dt: Duration,
) -> Result<(mpsc::Receiver<Vec<u16>>, Arc<AtomicBool>, Arc<AtomicBool>, Arc<AtomicU16>)> {
    ensure_port_exists(&port_name)?;

    let (tx, rx) = mpsc::channel::<Vec<u16>>();
    let stop = Arc::new(AtomicBool::new(false));
    let paused = Arc::new(AtomicBool::new(true));
    let decimation = Arc::new(AtomicU16::new(0));

    let stop2 = stop.clone();
    let paused2 = paused.clone();
    let dec2 = decimation.clone();

    thread::spawn(move || {
        if let Err(e) = reader_thread_packed(
            &port_name,
            baud,
            tx,
            stop2,
            paused2,
            dec2,
            flush_len,
            flush_dt,
        ) {
            eprintln!("[reader] error: {e:?}");
        }
    });

    Ok((rx, stop, paused, decimation))
}

fn reader_thread_packed(
    port_name: &str,
    baud: u32,
    tx: mpsc::Sender<Vec<u16>>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    decimation: Arc<AtomicU16>,
    flush_len: usize,
    flush_dt: Duration,
) -> Result<()> {
    let mut port = serialport::new(port_name, baud)
        .timeout(Duration::from_millis(10))
        .open()
        .with_context(|| format!("failed to open port {port_name}"))?;

    // Reduce chance of starting mid-frame
    let _ = port.clear(serialport::ClearBuffer::Input);

    let mut raw = [0u8; 32 * 1024];
    let mut buf: VecDeque<u8> = VecDeque::with_capacity(256 * 1024);
    let mut out: Vec<u16> = Vec::with_capacity(flush_len * 2);

    let mut last_flush = Instant::now();

    let mut phase: Option<usize> = None;
    let mut dec_count: u16 = 0;

    while !stop.load(Ordering::Relaxed) {
        if paused.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(10));
        }

        match port.read(&mut raw) {
            Ok(n) if n > 0 => buf.extend(&raw[..n]),
            _ => {}
        }

        // phase lock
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

        // decode: 3 bytes -> 2 samples
        while buf.len() >= 3 {
            let b0 = buf.pop_front().unwrap();
            let b1 = buf.pop_front().unwrap();
            let b2 = buf.pop_front().unwrap();
            let (s0, s1) = unpack_3bytes_to_2x12bits(b0, b1, b2);

            // Apply decimation per-sample
            let d = decimation.load(Ordering::Relaxed);

            for v in [s0, s1] {
                if dec_count >= d {
                    dec_count = 0;
                    out.push(v);
                } else {
                    dec_count += 1;
                }
            }
        }

        if out.len() >= flush_len || last_flush.elapsed() >= flush_dt {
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