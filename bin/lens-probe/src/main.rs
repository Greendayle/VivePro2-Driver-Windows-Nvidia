use std::{error::Error, fs};

use lens_distortion::{Eye, LensClient, LensLibrary};
use vive_hid::ViveDevice;

fn main() -> Result<(), Box<dyn Error>> {
	let config = ViveDevice::open_first()?.read_config()?;
	let stock: serde_json::Value = serde_json::from_str(&fs::read_to_string(
		r"C:\ProgramData\HTC\ViveSoftware\ViveVRRuntime\config\vive_lh\49d53fe82522\Config.json",
	)?)?;
	let stock_lens = &stock["inhouse_lens_correction"];
	println!(
		"calibration matches stock Config.json: {}",
		stock_lens == &config.inhouse_lens_correction
	);

	let lens = LensLibrary::new()?;
	lens.set_config(config.inhouse_lens_correction.clone())?;
	for eye in [Eye::Left, Eye::Right] {
		let projection = lens.project(eye)?;
		println!("{eye:?} projection: {projection:?}");
		for (u, v) in [(0.5, 0.0), (0.5, 0.5), (0.5, 1.0)] {
			let raw = lens.distort(eye, [u, v])?;
			let flipped = lens.distort(eye, [u, 1.0 - v])?;
			println!("{eye:?} u={u} v={v}: raw={raw:?}; flipped={flipped:?}");
		}
	}
	Ok(())
}
