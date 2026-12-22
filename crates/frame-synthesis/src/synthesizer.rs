use std::fmt;

use crate::{image::ImageError, Color, Image, Mat4};

#[derive(Clone, Copy, Debug)]
pub struct SynthesisInput<'a> {
	pub color: &'a Image<Color>,
	pub depth: Option<&'a Image<f32>>,
	pub motion_vectors: Option<&'a Image<[f32; 2]>>,
	pub rendered_world_from_clip: Mat4,
	pub target_clip_from_world: Mat4,
	pub motion_vector_scale: [f32; 2],
	pub motion_vector_offset: [f32; 2],
	pub max_hole_radius: u32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SynthesisStats {
	pub source_samples: u32,
	pub initially_covered: u32,
	pub holes_filled: u32,
	pub uncovered: u32,
}

#[derive(Clone, Debug)]
pub struct SynthesisOutput {
	pub image: Image<Color>,
	pub stats: SynthesisStats,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
	Image(ImageError),
	DimensionMismatch,
	MissingDepth,
}

impl fmt::Display for Error {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Image(error) => error.fmt(f),
			Self::DimensionMismatch => f.write_str("color and depth dimensions differ"),
			Self::MissingDepth => {
				f.write_str("depth is required when application motion vectors are absent")
			}
		}
	}
}

impl std::error::Error for Error {}

impl From<ImageError> for Error {
	fn from(value: ImageError) -> Self {
		Self::Image(value)
	}
}

pub fn synthesize(input: SynthesisInput<'_>) -> Result<SynthesisOutput, Error> {
	if let Some(depth) = input.depth {
		if depth.width() != input.color.width() || depth.height() != input.color.height() {
			return Err(Error::DimensionMismatch);
		}
	}
	if input.motion_vectors.is_some() {
		synthesize_vectors(&input)
	} else {
		synthesize_depth(&input)
	}
}

fn synthesize_vectors(input: &SynthesisInput<'_>) -> Result<SynthesisOutput, Error> {
	let vectors = input.motion_vectors.expect("vector path checked");
	let mut pixels = vec![[0.0; 4]; input.color.width() as usize * input.color.height() as usize];
	let mut covered = vec![false; pixels.len()];
	let mut stats = SynthesisStats::default();
	for y in 0..input.color.height() {
		for x in 0..input.color.width() {
			let target_uv = input.color.uv(x, y);
			let (vx, vy) = vectors.nearest_uv(target_uv);
			let motion = vectors.get(vx, vy);
			let source_uv = [
				target_uv[0]
					+ motion[0] * input.motion_vector_scale[0]
					+ input.motion_vector_offset[0],
				target_uv[1]
					+ motion[1] * input.motion_vector_scale[1]
					+ input.motion_vector_offset[1],
			];
			stats.source_samples += 1;
			if let Some(color) = input.color.sample_bilinear_uv(source_uv) {
				let index = y as usize * input.color.width() as usize + x as usize;
				pixels[index] = color;
				covered[index] = true;
				stats.initially_covered += 1;
			}
		}
	}
	finish(input, pixels, covered, stats)
}

fn synthesize_depth(input: &SynthesisInput<'_>) -> Result<SynthesisOutput, Error> {
	let depth = input.depth.ok_or(Error::MissingDepth)?;
	let width = input.color.width();
	let height = input.color.height();
	let mut pixels = vec![[0.0; 4]; width as usize * height as usize];
	let mut covered = vec![false; pixels.len()];
	let mut target_depth = vec![f32::INFINITY; pixels.len()];
	let mut stats = SynthesisStats::default();
	for y in 0..height {
		for x in 0..width {
			let source_depth = *depth.get(x, y);
			if !source_depth.is_finite() {
				continue;
			}
			let uv = input.color.uv(x, y);
			let clip = [uv[0] * 2.0 - 1.0, 1.0 - uv[1] * 2.0, source_depth, 1.0];
			let Some(world) = input.rendered_world_from_clip.project(clip) else {
				continue;
			};
			stats.source_samples += 1;
			let Some(target) = input
				.target_clip_from_world
				.project([world[0], world[1], world[2], 1.0])
			else {
				continue;
			};
			let target_uv = [(target[0] + 1.0) * 0.5, (1.0 - target[1]) * 0.5];
			if target_uv[0] < 0.0 || target_uv[0] > 1.0 || target_uv[1] < 0.0 || target_uv[1] > 1.0
			{
				continue;
			}
			let tx = (target_uv[0] * width as f32 - 0.5).round() as i32;
			let ty = (target_uv[1] * height as f32 - 0.5).round() as i32;
			if tx < 0 || ty < 0 || tx >= width as i32 || ty >= height as i32 {
				continue;
			}
			let index = ty as usize * width as usize + tx as usize;
			if target[2] < target_depth[index] {
				target_depth[index] = target[2];
				pixels[index] = *input.color.get(x, y);
				if !covered[index] {
					covered[index] = true;
					stats.initially_covered += 1;
				}
			}
		}
	}
	finish(input, pixels, covered, stats)
}

fn finish(
	input: &SynthesisInput<'_>,
	mut pixels: Vec<Color>,
	mut covered: Vec<bool>,
	mut stats: SynthesisStats,
) -> Result<SynthesisOutput, Error> {
	let width = input.color.width();
	let height = input.color.height();
	let original = pixels.clone();
	let original_covered = covered.clone();
	for y in 0..height {
		for x in 0..width {
			let index = y as usize * width as usize + x as usize;
			if original_covered[index] {
				continue;
			}
			if let Some(color) = nearest_covered(
				&original,
				&original_covered,
				width,
				height,
				x,
				y,
				input.max_hole_radius,
			) {
				pixels[index] = color;
				covered[index] = true;
				stats.holes_filled += 1;
			} else {
				stats.uncovered += 1;
			}
		}
	}
	Ok(SynthesisOutput {
		image: Image::from_vec(width, height, pixels)?,
		stats,
	})
}

fn nearest_covered(
	pixels: &[Color],
	covered: &[bool],
	width: u32,
	height: u32,
	x: u32,
	y: u32,
	max_radius: u32,
) -> Option<Color> {
	let mut best: Option<(u32, Color)> = None;
	for radius in 1..=max_radius {
		let radius = radius as i32;
		for dy in -radius..=radius {
			for dx in -radius..=radius {
				if dx.abs() != radius && dy.abs() != radius {
					continue;
				}
				let nx = x as i32 + dx;
				let ny = y as i32 + dy;
				if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
					continue;
				}
				let index = ny as usize * width as usize + nx as usize;
				if covered[index] {
					let distance = (dx * dx + dy * dy) as u32;
					if best.is_none_or(|(best_distance, _)| distance < best_distance) {
						best = Some((distance, pixels[index]));
					}
				}
			}
		}
		if best.is_some() {
			break;
		}
	}
	best.map(|(_, color)| color)
}
