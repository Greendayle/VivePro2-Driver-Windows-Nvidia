use std::error::Error as StdError;
use std::ffi::c_void;
use std::mem::size_of;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
	D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
	DXGI_FORMAT, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32_FLOAT,
	DXGI_FORMAT_R32_UINT,
};

use crate::{synthesize, Color, Image, Mat4, SynthesisInput};

use super::{
	CompletionQuery, D3d11DepthPoseVectorGenerator, D3d11LuminanceSampler,
	D3d11MotionVectorSynthesizer, DepthPoseVectorInput, MotionVectorSynthesis,
};

type TestResult<T = ()> = Result<T, Box<dyn StdError>>;

fn create_device() -> TestResult<(ID3D11Device, ID3D11DeviceContext)> {
	for driver_type in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
		let mut device = None;
		let mut context = None;
		let result = unsafe {
			D3D11CreateDevice(
				None,
				driver_type,
				HMODULE::default(),
				D3D11_CREATE_DEVICE_FLAG(0),
				Some(&[D3D_FEATURE_LEVEL_11_0]),
				D3D11_SDK_VERSION,
				Some(&mut device),
				None,
				Some(&mut context),
			)
		};
		if result.is_ok() {
			if let (Some(device), Some(context)) = (device, context) {
				return Ok((device, context));
			}
		}
	}
	Err("no D3D11 feature-level 11.0 device is available".into())
}

fn create_texture<T>(
	device: &ID3D11Device,
	width: u32,
	height: u32,
	format: DXGI_FORMAT,
	bind_flags: u32,
	data: Option<&[T]>,
) -> Result<ID3D11Texture2D, Box<dyn StdError>> {
	if let Some(data) = data {
		assert_eq!(data.len(), width as usize * height as usize);
	}
	let initial_data = data.map(|data| D3D11_SUBRESOURCE_DATA {
		pSysMem: data.as_ptr().cast::<c_void>(),
		SysMemPitch: width * size_of::<T>() as u32,
		SysMemSlicePitch: 0,
	});
	let mut texture = None;
	unsafe {
		device.CreateTexture2D(
			&D3D11_TEXTURE2D_DESC {
				Width: width,
				Height: height,
				MipLevels: 1,
				ArraySize: 1,
				Format: format,
				SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
					Count: 1,
					Quality: 0,
				},
				Usage: D3D11_USAGE_DEFAULT,
				BindFlags: bind_flags,
				CPUAccessFlags: 0,
				MiscFlags: 0,
			},
			initial_data
				.as_ref()
				.map(|data| data as *const D3D11_SUBRESOURCE_DATA),
			Some(&mut texture),
		)?;
	}
	Ok(texture.expect("successful CreateTexture2D returns a texture"))
}

fn srv(
	device: &ID3D11Device,
	texture: &ID3D11Texture2D,
) -> Result<ID3D11ShaderResourceView, Box<dyn StdError>> {
	let mut view = None;
	unsafe {
		device.CreateShaderResourceView(texture, None, Some(&mut view))?;
	}
	Ok(view.expect("successful CreateShaderResourceView returns a view"))
}

fn uav(
	device: &ID3D11Device,
	texture: &ID3D11Texture2D,
) -> Result<ID3D11UnorderedAccessView, Box<dyn StdError>> {
	let mut view = None;
	unsafe {
		device.CreateUnorderedAccessView(texture, None, Some(&mut view))?;
	}
	Ok(view.expect("successful CreateUnorderedAccessView returns a view"))
}

fn uint_buffer(
	device: &ID3D11Device,
	elements: u32,
) -> Result<(ID3D11Buffer, ID3D11UnorderedAccessView), Box<dyn StdError>> {
	let mut buffer = None;
	unsafe {
		device.CreateBuffer(
			&D3D11_BUFFER_DESC {
				ByteWidth: elements * size_of::<u32>() as u32,
				Usage: D3D11_USAGE_DEFAULT,
				BindFlags: D3D11_BIND_UNORDERED_ACCESS.0 as u32,
				..Default::default()
			},
			None,
			Some(&mut buffer),
		)?;
	}
	let buffer = buffer.expect("successful CreateBuffer returns a buffer");
	let mut view = None;
	unsafe {
		device.CreateUnorderedAccessView(
			&buffer,
			Some(&D3D11_UNORDERED_ACCESS_VIEW_DESC {
				Format: DXGI_FORMAT_R32_UINT,
				ViewDimension: D3D11_UAV_DIMENSION_BUFFER,
				Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
					Buffer: D3D11_BUFFER_UAV {
						FirstElement: 0,
						NumElements: elements,
						Flags: 0,
					},
				},
			}),
			Some(&mut view),
		)?;
	}
	Ok((
		buffer,
		view.expect("successful buffer UAV creation returns a view"),
	))
}

fn read_texture<T: Default + Clone>(
	device: &ID3D11Device,
	context: &ID3D11DeviceContext,
	source: &ID3D11Texture2D,
	width: u32,
	height: u32,
	format: DXGI_FORMAT,
) -> Result<Vec<T>, Box<dyn StdError>> {
	let staging = create_texture::<T>(device, width, height, format, 0, None)?;
	let mut desc = D3D11_TEXTURE2D_DESC::default();
	unsafe { staging.GetDesc(&mut desc) };
	desc.Usage = D3D11_USAGE_STAGING;
	desc.BindFlags = 0;
	desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
	let mut staging_read = None;
	unsafe {
		device.CreateTexture2D(&desc, None, Some(&mut staging_read))?;
	}
	let staging_read = staging_read.expect("successful staging texture creation returns a texture");
	unsafe {
		context.CopyResource(&staging_read, source);
		let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
		context.Map(&staging_read, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
		assert!(!mapped.pData.is_null());
		let mut output = vec![T::default(); width as usize * height as usize];
		let row_bytes = width as usize * size_of::<T>();
		for y in 0..height as usize {
			std::ptr::copy_nonoverlapping(
				mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize),
				output.as_mut_ptr().add(y * width as usize).cast::<u8>(),
				row_bytes,
			);
		}
		context.Unmap(&staging_read, 0);
		Ok(output)
	}
}

fn read_buffer(
	device: &ID3D11Device,
	context: &ID3D11DeviceContext,
	source: &ID3D11Buffer,
	elements: u32,
) -> Result<Vec<u32>, Box<dyn StdError>> {
	let mut staging = None;
	unsafe {
		device.CreateBuffer(
			&D3D11_BUFFER_DESC {
				ByteWidth: elements * size_of::<u32>() as u32,
				Usage: D3D11_USAGE_STAGING,
				CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
				..Default::default()
			},
			None,
			Some(&mut staging),
		)?;
	}
	let staging = staging.expect("successful staging buffer creation returns a buffer");
	unsafe {
		context.CopyResource(&staging, source);
		let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
		context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
		let output =
			std::slice::from_raw_parts(mapped.pData.cast::<u32>(), elements as usize).to_vec();
		context.Unmap(&staging, 0);
		Ok(output)
	}
}

fn wait(context: &ID3D11DeviceContext, query: &CompletionQuery) -> TestResult {
	unsafe { context.Flush() };
	for _ in 0..5_000 {
		if query.is_complete()? {
			return Ok(());
		}
		thread::sleep(Duration::from_millis(1));
	}
	Err("D3D11 completion query timed out".into())
}

fn pattern(width: u32, height: u32) -> Vec<Color> {
	(0..height)
		.flat_map(|y| (0..width).map(move |x| [x as f32, y as f32, 0.25, 1.0]))
		.collect()
}

fn assert_colors_close(actual: &[Color], expected: &[Color]) {
	assert_eq!(actual.len(), expected.len());
	for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
		for channel in 0..4 {
			assert!(
				(actual[channel] - expected[channel]).abs() < 1e-5,
				"pixel {index} channel {channel}: {} != {}",
				actual[channel],
				expected[channel]
			);
		}
	}
}

#[test]
fn motion_vector_device_synthesis() -> TestResult {
	let (device, context) = create_device()?;
	let (width, height) = (4, 2);
	let colors = pattern(width, height);
	let motion = vec![[1.0 / width as f32, 0.0]; width as usize * height as usize];
	let color_texture = create_texture(
		&device,
		width,
		height,
		DXGI_FORMAT_R32G32B32A32_FLOAT,
		D3D11_BIND_SHADER_RESOURCE.0 as u32,
		Some(&colors),
	)?;
	let motion_texture = create_texture(
		&device,
		width,
		height,
		DXGI_FORMAT_R32G32_FLOAT,
		D3D11_BIND_SHADER_RESOURCE.0 as u32,
		Some(&motion),
	)?;
	let output_texture = create_texture::<Color>(
		&device,
		width,
		height,
		DXGI_FORMAT_R32G32B32A32_FLOAT,
		D3D11_BIND_UNORDERED_ACCESS.0 as u32,
		None,
	)?;
	let color_srv = srv(&device, &color_texture)?;
	let motion_srv = srv(&device, &motion_texture)?;
	let output_uav = uav(&device, &output_texture)?;
	let synthesizer = D3d11MotionVectorSynthesizer::new(&device, &context)?;
	synthesizer.synthesize(MotionVectorSynthesis {
		color: &color_srv,
		motion_vectors: &motion_srv,
		output: &output_uav,
		width,
		height,
		motion_vector_scale: [1.0, 1.0],
		motion_vector_offset: [0.0, 0.0],
	})?;
	wait(&context, &synthesizer.completion)?;
	let actual = read_texture::<Color>(
		&device,
		&context,
		&output_texture,
		width,
		height,
		DXGI_FORMAT_R32G32B32A32_FLOAT,
	)?;
	for y in 0..height as usize {
		for x in 0..width as usize - 1 {
			assert_colors_close(
				&actual[y * 4 + x..=y * 4 + x],
				&colors[y * 4 + x + 1..=y * 4 + x + 1],
			);
		}
		assert_eq!(actual[y * 4 + 3], [0.0; 4]);
	}
	Ok(())
}

#[test]
fn depth_pose_device_matches_cpu_reference() -> TestResult {
	let (device, context) = create_device()?;
	let (width, height) = (4, 2);
	let colors = pattern(width, height);
	let depths = vec![0.5f32; width as usize * height as usize];
	let color_image = Image::from_vec(width, height, colors.clone())?;
	let depth_image = Image::from_vec(width, height, depths.clone())?;
	let target_clip_from_world = Mat4::translation(2.0 / width as f32, 0.0, 0.0);
	let reference = synthesize(SynthesisInput {
		color: &color_image,
		depth: Some(&depth_image),
		motion_vectors: None,
		rendered_world_from_clip: Mat4::IDENTITY,
		target_clip_from_world,
		motion_vector_scale: [1.0, 1.0],
		motion_vector_offset: [0.0, 0.0],
		max_hole_radius: 2,
	})?;

	let color_texture = create_texture(
		&device,
		width,
		height,
		DXGI_FORMAT_R32G32B32A32_FLOAT,
		D3D11_BIND_SHADER_RESOURCE.0 as u32,
		Some(&colors),
	)?;
	let depth_texture = create_texture(
		&device,
		width,
		height,
		DXGI_FORMAT_R32_FLOAT,
		D3D11_BIND_SHADER_RESOURCE.0 as u32,
		Some(&depths),
	)?;
	let motion_texture = create_texture::<[f32; 2]>(
		&device,
		width,
		height,
		DXGI_FORMAT_R32G32_FLOAT,
		D3D11_BIND_SHADER_RESOURCE.0 as u32 | D3D11_BIND_UNORDERED_ACCESS.0 as u32,
		None,
	)?;
	let output_texture = create_texture::<Color>(
		&device,
		width,
		height,
		DXGI_FORMAT_R32G32B32A32_FLOAT,
		D3D11_BIND_UNORDERED_ACCESS.0 as u32,
		None,
	)?;
	let (target_depth_buffer, target_depth_uav) = uint_buffer(&device, width * height)?;
	let depth_srv = srv(&device, &depth_texture)?;
	let motion_srv = srv(&device, &motion_texture)?;
	let motion_uav = uav(&device, &motion_texture)?;
	let color_srv = srv(&device, &color_texture)?;
	let output_uav = uav(&device, &output_texture)?;

	let mut generator = D3d11DepthPoseVectorGenerator::new(&device, &context)?;
	generator.generate(DepthPoseVectorInput {
		depth: &depth_srv,
		motion_vectors: &motion_uav,
		target_depth: &target_depth_uav,
		width,
		height,
		rendered_world_from_clip: Mat4::IDENTITY,
		target_clip_from_world,
		max_hole_radius: 2,
	})?;
	wait(&context, &generator.completion)?;
	let generated_motion = read_texture::<[f32; 2]>(
		&device,
		&context,
		&motion_texture,
		width,
		height,
		DXGI_FORMAT_R32G32_FLOAT,
	)?;
	let target_depth = read_buffer(&device, &context, &target_depth_buffer, width * height)?;
	for y in 0..height as usize {
		let row = y * width as usize;
		assert_eq!(generated_motion[row], [0.0, 0.0]);
		assert_eq!(target_depth[row], u32::MAX);
		for x in 1..width as usize {
			assert_eq!(generated_motion[row + x], [-0.25, 0.0]);
			assert_eq!(target_depth[row + x], 0.5f32.to_bits());
		}
	}
	let synthesizer = D3d11MotionVectorSynthesizer::new(&device, &context)?;
	synthesizer.synthesize(MotionVectorSynthesis {
		color: &color_srv,
		motion_vectors: &motion_srv,
		output: &output_uav,
		width,
		height,
		motion_vector_scale: [1.0, 1.0],
		motion_vector_offset: [0.0, 0.0],
	})?;
	wait(&context, &synthesizer.completion)?;
	let actual = read_texture::<Color>(
		&device,
		&context,
		&output_texture,
		width,
		height,
		DXGI_FORMAT_R32G32B32A32_FLOAT,
	)?;
	assert_colors_close(&actual, reference.image.pixels());
	Ok(())
}

#[test]
fn luminance_device_readback() -> TestResult {
	let (device, context) = create_device()?;
	let (width, height) = (4, 4);
	let colors = vec![[1.0f32, 1.0, 1.0, 1.0]; width as usize * height as usize];
	let color_texture = create_texture(
		&device,
		width,
		height,
		DXGI_FORMAT_R32G32B32A32_FLOAT,
		D3D11_BIND_SHADER_RESOURCE.0 as u32,
		Some(&colors),
	)?;
	let color_srv = srv(&device, &color_texture)?;
	let mut sampler = D3d11LuminanceSampler::new(&device, &context)?;
	sampler.submit(&color_srv, width, height)?;
	unsafe { context.Flush() };
	let mut measurement = None;
	for _ in 0..5_000 {
		if let Some(value) = sampler.try_read()? {
			measurement = Some(value);
			break;
		}
		thread::sleep(Duration::from_millis(1));
	}
	let measurement = measurement.ok_or("luminance readback timed out")?;
	assert_eq!(measurement.samples, 16);
	let expected_log = 128.0f32 / 255.0 * 32.0 - 16.0;
	assert!((measurement.average_log2_luminance - expected_log).abs() < 1e-6);
	assert!((measurement.geometric_mean_luminance - expected_log.exp2()).abs() < 1e-6);
	assert_eq!(sampler.pending_samples(), 0);
	Ok(())
}
