use anyhow::Result;
use clap::Parser;

use rp2350_wave_viewer::args::Args;
use rp2350_wave_viewer::decode::{Pack2In3BitsDecoder, READ_BUF_SIZE};
use rp2350_wave_viewer::filter::DecimationFilter;
use rp2350_wave_viewer::params::ParamsBuilder;
use rp2350_wave_viewer::reader::spawn_reader;
use rp2350_wave_viewer::viewer::ViewerApp;

fn main() -> Result<()> {
    let args = Args::parse();

    let mut builder = ParamsBuilder::new();
    builder.param0.set_value_range(1000, 0, 4095);
    let params = builder.build();
    let params_clone = params.clone();
    let filter = DecimationFilter::new();
    let decoder = Pack2In3BitsDecoder::new(filter);

    let rx = spawn_reader(
        decoder,
        READ_BUF_SIZE, 
        params_clone, 
        &args,
    )?;
    
    let native_options = eframe::NativeOptions::default();
    let app: ViewerApp<u16> = ViewerApp::new(rx, params);
    eframe::run_native(
        "RP2350 ADC Viewer", 
        native_options, 
        Box::new(|_cc| Ok(Box::new(app)))
    ).expect("eframe::run_native failed");

    Ok(())
}

