use std::{
	env,
	error::Error,
	fs, io,
	path::{Path, PathBuf},
};

use lens_distortion::{Eye, LensClient, LensLibrary};
use vive_hid::ViveDevice;

fn find_stock_config(serial: Option<&str>) -> io::Result<PathBuf> {
	let program_data = env::var_os("ProgramData")
		.or_else(|| env::var_os("PROGRAMDATA"))
		.ok_or_else(|| {
			io::Error::new(
				io::ErrorKind::NotFound,
				"ProgramData environment variable is not set",
			)
		})?;
	let root = Path::new(&program_data)
		.join("HTC")
		.join("ViveSoftware")
		.join("ViveVRRuntime")
		.join("config")
		.join("vive_lh");
	let mut configs = Vec::new();
	for entry in fs::read_dir(&root)? {
		let entry = entry?;
		if entry.file_type()?.is_dir() {
			let config_path = entry.path().join("Config.json");
			if config_path.is_file() {
				configs.push(config_path);
			}
		}
	}
	configs.sort();
	if let Some(serial) = serial {
		if let Some(config_path) = configs.iter().find(|config_path| {
			fs::read_to_string(config_path)
				.ok()
				.and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
				.is_some_and(|config| {
					config
						.get("device_serial_number")
						.and_then(|serial| serial.as_str())
						.is_some_and(|found| found.eq_ignore_ascii_case(serial))
				})
		}) {
			return Ok(config_path.clone());
		}
	}
	configs.into_iter().next().ok_or_else(|| {
		io::Error::new(
			io::ErrorKind::NotFound,
			format!(
				"no Config.json found in a subdirectory of {}",
				root.display()
			),
		)
	})
}

fn main() -> Result<(), Box<dyn Error>> {
	let device = ViveDevice::open_first()?;
	let config = device.read_config()?;
	let serial = device.read_devsn().ok();
	let stock_path = find_stock_config(serial.as_deref().map(str::trim))?;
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
