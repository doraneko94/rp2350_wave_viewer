use anyhow::Result;
use clap::Parser;

use rp2350_wave_viewer::args::Args;
use rp2350_wave_viewer::decode::{LsbBitsDecoder,  READ_BUF_SIZE};
use rp2350_wave_viewer::filter::{MovAveFilter};
use rp2350_wave_viewer::params::ParamsBuilder;
use rp2350_wave_viewer::reader::spawn_reader;
use rp2350_wave_viewer::viewer::ViewerAxisY;
use rp2350_wave_viewer::viewer::plot::PlotApp;

fn main() -> Result<()> {
    let args = Args::parse();

    let mut builder = ParamsBuilder::new();
    builder.param0.set_value_range(1000, 0, 4095);
    builder.param1.set_value_range(32, 1, 256);
    let params = builder.build();
    let params_clone = params.clone();
    let filter = MovAveFilter::new(params.clone());
    let decoder = LsbBitsDecoder::new(filter);
    let y_axis = ViewerAxisY::new_with_autoscale();

    let rx = spawn_reader(
        decoder,
        READ_BUF_SIZE, 
        params_clone, 
        &args,
    )?;
    
    let native_options = eframe::NativeOptions::default();
    let app: PlotApp<f64> = PlotApp::new(rx, params, y_axis);
    eframe::run_native(
        "RP2350 PIO Viewer", 
        native_options, 
        Box::new(|_cc| Ok(Box::new(app)))
    ).expect("eframe::run_native failed");

    Ok(())
}

