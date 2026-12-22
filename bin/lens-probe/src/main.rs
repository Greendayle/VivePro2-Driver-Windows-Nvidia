use std::{
	error::Error,
	fs, io,
	path::{Path, PathBuf},
};

use lens_distortion::{Eye, LensClient, LensLibrary};
use vive_hid::ViveDevice;

fn find_stock_config() -> io::Result<PathBuf> {
	let root = Path::new(r"C:\ProgramData\HTC\ViveSoftware\ViveVRRuntime\config\vive_lh");
	for entry in fs::read_dir(root)? {
		let entry = entry?;
		if entry.file_type()?.is_dir() {
			let config = entry.path().join("Config.json");
			if config.is_file() {
				return Ok(config);
			}
		}
	}
	Err(io::Error::new(
		io::ErrorKind::NotFound,
		format!(
			"no Config.json found in a subdirectory of {}",
			root.display()
		),
	))
}

fn main() -> Result<(), Box<dyn Error>> {
	let config = ViveDevice::open_first()?.read_config()?;
	let stock_path = find_stock_config()?;
	println!("stock calibration: {}", stock_path.display());
	let stock: serde_json::Value = serde_json::from_str(&fs::read_to_string(stock_path)?)?;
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
