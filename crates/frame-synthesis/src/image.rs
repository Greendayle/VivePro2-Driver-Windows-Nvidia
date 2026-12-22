use std::fmt;

pub type Color = [f32; 4];

#[derive(Clone, Debug)]
pub struct Image<T> {
	width: u32,
	height: u32,
	pixels: Vec<T>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageError {
	ZeroSize,
	LengthMismatch,
}

impl fmt::Display for ImageError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::ZeroSize => f.write_str("image dimensions must be nonzero"),
			Self::LengthMismatch => f.write_str("pixel count does not match image dimensions"),
		}
	}
}

impl std::error::Error for ImageError {}

impl<T: Clone> Image<T> {
	pub fn from_element(width: u32, height: u32, value: T) -> Self {
		Self {
			width,
			height,
			pixels: vec![value; width as usize * height as usize],
		}
	}
}

impl<T> Image<T> {
	pub fn from_vec(width: u32, height: u32, pixels: Vec<T>) -> Result<Self, ImageError> {
		if width == 0 || height == 0 {
			return Err(ImageError::ZeroSize);
		}
		if pixels.len() != width as usize * height as usize {
			return Err(ImageError::LengthMismatch);
		}
		Ok(Self {
			width,
			height,
			pixels,
		})
	}

	pub fn width(&self) -> u32 {
		self.width
	}

	pub fn height(&self) -> u32 {
		self.height
	}

	pub fn pixels(&self) -> &[T] {
		&self.pixels
	}

	pub fn get(&self, x: u32, y: u32) -> &T {
		&self.pixels[y as usize * self.width as usize + x as usize]
	}

	pub fn set(&mut self, x: u32, y: u32, value: T) {
		self.pixels[y as usize * self.width as usize + x as usize] = value;
	}

	pub(crate) fn uv(&self, x: u32, y: u32) -> [f32; 2] {
		[
			(x as f32 + 0.5) / self.width as f32,
			(y as f32 + 0.5) / self.height as f32,
		]
	}

	pub(crate) fn nearest_uv(&self, uv: [f32; 2]) -> (u32, u32) {
		let x = (uv[0] * self.width as f32)
			.floor()
			.clamp(0.0, self.width as f32 - 1.0);
		let y = (uv[1] * self.height as f32)
			.floor()
			.clamp(0.0, self.height as f32 - 1.0);
		(x as u32, y as u32)
	}
}

impl Image<Color> {
	pub(crate) fn sample_bilinear_uv(&self, uv: [f32; 2]) -> Option<Color> {
		if uv.iter().any(|v| !v.is_finite() || *v < 0.0 || *v > 1.0) {
			return None;
		}
		let x = (uv[0] * self.width as f32 - 0.5).clamp(0.0, self.width as f32 - 1.0);
		let y = (uv[1] * self.height as f32 - 0.5).clamp(0.0, self.height as f32 - 1.0);
		let x0 = x.floor() as u32;
		let y0 = y.floor() as u32;
		let x1 = (x0 + 1).min(self.width - 1);
		let y1 = (y0 + 1).min(self.height - 1);
		let fx = x - x0 as f32;
		let fy = y - y0 as f32;
		let mut out = [0.0; 4];
		for channel in 0..4 {
			let top = self.get(x0, y0)[channel] * (1.0 - fx) + self.get(x1, y0)[channel] * fx;
			let bottom = self.get(x0, y1)[channel] * (1.0 - fx) + self.get(x1, y1)[channel] * fx;
			out[channel] = top * (1.0 - fy) + bottom * fy;
		}
		Some(out)
	}
}
