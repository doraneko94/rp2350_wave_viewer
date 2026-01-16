use anyhow::Result;
use std::sync::mpsc;
use std::thread;

use crate::args::Args;
use crate::data::Data;
use crate::decode::{Decoder, search_port};
use crate::filter::Filter;
use crate::params::ArcParams;

pub fn spawn_reader<D, F, TI, TO>(
    mut decoder: D,
    write_buf_size: usize,
    params: ArcParams,
    args: &Args
) -> Result<mpsc::Receiver<Vec<TO>>> 
where
    D: Decoder<F, TO> + 'static,
    F: Filter<TI, TO>,
    TI: Data,
    TO: Data + 'static
{
    search_port(args)?;

    let (tx, rx) = mpsc::channel::<Vec<TO>>();

    let port_name = args.port.clone();
    let baud = args.baud;

    thread::spawn(move || {
        if let Err(e) = decoder.reader_thread(
            tx,
            &port_name, 
            baud,
            write_buf_size,
            params
        ) {
            eprintln!("[reader] error: {e:?}");
        }
    });

    Ok(rx)
}

/*fn reader_thread<TO: Data>(
    tx: mpsc::Sender<Vec<TO>>,
    port_name: &str,
    baud: u32,
    write_buf_size: usize,
    params: ArcParams
) -> Result<()> {
    let mut port = serialport::new(port_name, baud)
        .timeout(Duration::from_millis(10))
        .open()
        .with_context(|| format!("failed to open port {port_name}"))?;

    let _ = port.clear(serialport::ClearBuffer::Input);

    let mut raw = [0u8; 32 * 1024];
    let mut buf: VecDeque<u8> = VecDeque::with_capacity(256 * 1024);
    let mut out: Vec<TO> = Vec::with_capacity(write_buf_size);
    let mut last_flush = Instant::now();

    let mut decimation_count: isize = 0;

    let mut phase: Option<usize> = None;

    while !params.stop.load(Ordering::Relaxed) {
        if params.paused.load(Ordering::Relaxed) {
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
                if decimation_count >= params.param0.load(Ordering::Relaxed) {
                    decimation_count = 0;
                    out.push(TO::from_u16(v).unwrap());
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
}*/