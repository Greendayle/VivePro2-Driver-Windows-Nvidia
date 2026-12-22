use std::ffi::c_void;
use std::fmt;
use std::mem::size_of;

use windows::core::{s, Error as WindowsError, HRESULT, PCSTR};
use windows::Win32::Foundation::{E_POINTER, S_FALSE};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D11::*;

mod depth_pose;
pub use depth_pose::{D3d11DepthPoseVectorGenerator, DepthPoseVectorInput};
#[cfg(test)]
mod device_tests;

const THREAD_GROUP_SIZE: u32 = 8;
const MAX_THREAD_GROUPS: u32 = 65_535;

const MOTION_VECTOR_SHADER: &[u8] = br#"
Texture2D<float4> sourceColor : register(t0);
Texture2D<float2> sourceMotion : register(t1);
RWTexture2D<float4> target : register(u0);
SamplerState pointSampler : register(s0);
SamplerState linearSampler : register(s1);

cbuffer SynthesisConstants : register(b0)
{
	float2 motionScale;
	float2 motionOffset;
	uint2 outputSize;
	uint2 padding;
};

[numthreads(8, 8, 1)]
void main(uint3 threadId : SV_DispatchThreadID)
{
	if (threadId.x >= outputSize.x || threadId.y >= outputSize.y)
	{
		return;
	}

	float2 targetUv = (float2(threadId.xy) + 0.5f) / float2(outputSize);
	float2 motion = sourceMotion.SampleLevel(pointSampler, targetUv, 0.0f);
	float2 sourceUv = targetUv + motion * motionScale + motionOffset;
	bool inside = all(sourceUv >= 0.0f) && all(sourceUv <= 1.0f);
	target[threadId.xy] = inside
		? sourceColor.SampleLevel(linearSampler, sourceUv, 0.0f)
		: float4(0.0f, 0.0f, 0.0f, 0.0f);
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct SynthesisConstants {
	motion_scale: [f32; 2],
	motion_offset: [f32; 2],
	output_size: [u32; 2],
	padding: [u32; 2],
}

const _: [(); 32] = [(); size_of::<SynthesisConstants>()];

#[derive(Clone, Copy)]
pub struct MotionVectorSynthesis<'a> {
	pub color: &'a ID3D11ShaderResourceView,
	pub motion_vectors: &'a ID3D11ShaderResourceView,
	pub output: &'a ID3D11UnorderedAccessView,
	pub width: u32,
	pub height: u32,
	pub motion_vector_scale: [f32; 2],
	pub motion_vector_offset: [f32; 2],
}

#[derive(Debug)]
pub enum Error {
	ZeroSize,
	TooManyThreadGroups,
	HoleRadiusTooLarge,
	ReadbackQueueFull,
	Windows(WindowsError),
	ShaderCompilation { code: HRESULT, diagnostics: String },
}

impl fmt::Display for Error {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::ZeroSize => f.write_str("output dimensions must be nonzero"),
			Self::TooManyThreadGroups => {
				f.write_str("output dimensions exceed D3D11 dispatch limits")
			}
			Self::HoleRadiusTooLarge => f.write_str("depth/pose hole radius exceeds 16 pixels"),
			Self::ReadbackQueueFull => f.write_str("all luminance readback slots are in flight"),
			Self::Windows(error) => error.fmt(f),
			Self::ShaderCompilation { code, diagnostics } => {
				write!(f, "HLSL compilation failed ({code:?}): {diagnostics}")
			}
		}
	}
}

impl std::error::Error for Error {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Self::Windows(error) => Some(error),
			_ => None,
		}
	}
}

impl From<WindowsError> for Error {
	fn from(value: WindowsError) -> Self {
		Self::Windows(value)
	}
}

pub struct CompletionQuery {
	context: ID3D11DeviceContext,
	query: ID3D11Query,
}

impl CompletionQuery {
	pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self, Error> {
		let mut query = None;
		unsafe {
			device.CreateQuery(
				&D3D11_QUERY_DESC {
					Query: D3D11_QUERY_EVENT,
					MiscFlags: 0,
				},
				Some(&mut query),
			)?;
		}
		Ok(Self {
			context: context.clone(),
			query: query.ok_or_else(null_interface)?,
		})
	}

	pub fn mark(&self) {
		unsafe { self.context.End(&self.query) };
	}

	pub fn is_complete(&self) -> Result<bool, Error> {
		query_complete(&self.context, &self.query)
	}
}

pub struct D3d11MotionVectorSynthesizer {
	context: ID3D11DeviceContext,
	shader: ID3D11ComputeShader,
	constants: ID3D11Buffer,
	point_sampler: ID3D11SamplerState,
	linear_sampler: ID3D11SamplerState,
	completion: CompletionQuery,
}

impl D3d11MotionVectorSynthesizer {
	pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self, Error> {
		let bytecode = compile_shader(MOTION_VECTOR_SHADER, s!("motion_vectors.hlsl"))?;
		let mut shader = None;
		unsafe {
			device.CreateComputeShader(
				std::slice::from_raw_parts(
					bytecode.GetBufferPointer().cast::<u8>(),
					bytecode.GetBufferSize(),
				),
				None,
				Some(&mut shader),
			)?;
		}

		let mut constants = None;
		unsafe {
			device.CreateBuffer(
				&D3D11_BUFFER_DESC {
					ByteWidth: size_of::<SynthesisConstants>() as u32,
					Usage: D3D11_USAGE_DEFAULT,
					BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
					..Default::default()
				},
				None,
				Some(&mut constants),
			)?;
		}

		Ok(Self {
			context: context.clone(),
			shader: shader.ok_or_else(null_interface)?,
			constants: constants.ok_or_else(null_interface)?,
			point_sampler: create_sampler(device, D3D11_FILTER_MIN_MAG_MIP_POINT)?,
			linear_sampler: create_sampler(device, D3D11_FILTER_MIN_MAG_MIP_LINEAR)?,
			completion: CompletionQuery::new(device, context)?,
		})
	}

	pub fn synthesize(&self, input: MotionVectorSynthesis<'_>) -> Result<(), Error> {
		if input.width == 0 || input.height == 0 {
			return Err(Error::ZeroSize);
		}
		let groups_x = input.width.div_ceil(THREAD_GROUP_SIZE);
		let groups_y = input.height.div_ceil(THREAD_GROUP_SIZE);
		if groups_x > MAX_THREAD_GROUPS || groups_y > MAX_THREAD_GROUPS {
			return Err(Error::TooManyThreadGroups);
		}

		let constants = SynthesisConstants {
			motion_scale: input.motion_vector_scale,
			motion_offset: input.motion_vector_offset,
			output_size: [input.width, input.height],
			padding: [0; 2],
		};
		let shader_resources = [
			Some(input.color.clone()),
			Some(input.motion_vectors.clone()),
		];
		let output = [Some(input.output.clone())];
		let samplers = [
			Some(self.point_sampler.clone()),
			Some(self.linear_sampler.clone()),
		];
		let constant_buffers = [Some(self.constants.clone())];

		unsafe {
			self.context.UpdateSubresource(
				&self.constants,
				0,
				None,
				(&constants as *const SynthesisConstants).cast::<c_void>(),
				0,
				0,
			);
			self.context.CSSetShader(&self.shader, None);
			self.context
				.CSSetConstantBuffers(0, Some(&constant_buffers));
			self.context.CSSetSamplers(0, Some(&samplers));
			self.context
				.CSSetShaderResources(0, Some(&shader_resources));
			self.context
				.CSSetUnorderedAccessViews(0, 1, Some(output.as_ptr()), None);
			self.context.Dispatch(groups_x, groups_y, 1);
			self.clear_bindings();
			self.completion.mark();
		}
		Ok(())
	}

	pub fn is_complete(&self) -> Result<bool, Error> {
		self.completion.is_complete()
	}

	unsafe fn clear_bindings(&self) {
		self.context.CSSetShaderResources(0, Some(&[None, None]));
		self.context
			.CSSetUnorderedAccessViews(0, 1, Some([None].as_ptr()), None);
		self.context.CSSetConstantBuffers(0, Some(&[None]));
		self.context.CSSetSamplers(0, Some(&[None, None]));
		self.context.CSSetShader(None, None);
	}
}

fn compile_shader(
	source: &[u8],
	name: PCSTR,
) -> Result<windows::Win32::Graphics::Direct3D::ID3DBlob, Error> {
	compile_shader_entry(source, name, s!("main"))
}

fn compile_shader_entry(
	source: &[u8],
	name: PCSTR,
	entry: PCSTR,
) -> Result<windows::Win32::Graphics::Direct3D::ID3DBlob, Error> {
	let mut bytecode = None;
	let mut compiler_errors = None;
	let result = unsafe {
		D3DCompile(
			source.as_ptr().cast::<c_void>(),
			source.len(),
			name,
			None,
			None,
			entry,
			s!("cs_5_0"),
			D3DCOMPILE_OPTIMIZATION_LEVEL3,
			0,
			&mut bytecode,
			Some(&mut compiler_errors),
		)
	};
	if let Err(error) = result {
		let diagnostics = compiler_errors.map_or_else(
			|| "shader compiler returned no diagnostics".to_owned(),
			|blob| {
				let bytes = unsafe {
					std::slice::from_raw_parts(
						blob.GetBufferPointer().cast::<u8>(),
						blob.GetBufferSize(),
					)
				};
				String::from_utf8_lossy(bytes)
					.trim_end_matches('\0')
					.to_owned()
			},
		);
		return Err(Error::ShaderCompilation {
			code: error.code(),
			diagnostics,
		});
	}
	bytecode.ok_or_else(null_interface)
}

fn create_sampler(
	device: &ID3D11Device,
	filter: D3D11_FILTER,
) -> Result<ID3D11SamplerState, Error> {
	let mut sampler = None;
	unsafe {
		device.CreateSamplerState(
			&D3D11_SAMPLER_DESC {
				Filter: filter,
				AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
				AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
				AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
				MaxAnisotropy: 1,
				ComparisonFunc: D3D11_COMPARISON_NEVER,
				BorderColor: [0.0; 4],
				MinLOD: 0.0,
				MaxLOD: D3D11_FLOAT32_MAX,
				..Default::default()
			},
			Some(&mut sampler),
		)?;
	}
	sampler.ok_or_else(null_interface)
}

fn null_interface() -> Error {
	WindowsError::from_hresult(E_POINTER).into()
}

const LUMINANCE_BINS: usize = 256;
const LUMINANCE_GRID_LIMIT: u32 = 128;
const READBACK_SLOTS: usize = 4;
const MIN_LOG_LUMINANCE: f32 = -16.0;
const MAX_LOG_LUMINANCE: f32 = 16.0;

const LUMINANCE_SHADER: &[u8] = br#"
Texture2D<float4> sourceColor : register(t0);
RWBuffer<uint> histogram : register(u0);

cbuffer LuminanceConstants : register(b0)
{
	uint2 sourceSize;
	uint sampleStride;
	uint padding;
};

[numthreads(8, 8, 1)]
void main(uint3 threadId : SV_DispatchThreadID)
{
	uint2 sampleCount = (sourceSize + sampleStride - 1u) / sampleStride;
	if (threadId.x >= sampleCount.x || threadId.y >= sampleCount.y)
	{
		return;
	}

	uint2 pixel = min(
		threadId.xy * sampleStride + sampleStride / 2u,
		sourceSize - 1u
	);
	float3 color = sourceColor.Load(int3(pixel, 0)).rgb;
	float luminance = dot(color, float3(0.2126f, 0.7152f, 0.0722f));
	float logLuminance = clamp(log2(max(luminance, 0.000015258789f)), -16.0f, 16.0f);
	uint bin = (uint)(((logLuminance + 16.0f) * (255.0f / 32.0f)) + 0.5f);
	InterlockedAdd(histogram[bin], 1u);
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct LuminanceConstants {
	source_size: [u32; 2],
	sample_stride: u32,
	padding: u32,
}

const _: [(); 16] = [(); size_of::<LuminanceConstants>()];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LuminanceMeasurement {
	pub sequence: u64,
	pub samples: u64,
	pub average_log2_luminance: f32,
	pub geometric_mean_luminance: f32,
}

struct ReadbackSlot {
	staging: ID3D11Buffer,
	query: ID3D11Query,
	sequence: Option<u64>,
}

pub struct D3d11LuminanceSampler {
	context: ID3D11DeviceContext,
	shader: ID3D11ComputeShader,
	constants: ID3D11Buffer,
	histogram: ID3D11Buffer,
	histogram_view: ID3D11UnorderedAccessView,
	slots: Vec<ReadbackSlot>,
	next_slot: usize,
	next_sequence: u64,
	latest: Option<LuminanceMeasurement>,
}

impl D3d11LuminanceSampler {
	pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self, Error> {
		let bytecode = compile_shader(LUMINANCE_SHADER, s!("luminance.hlsl"))?;
		let mut shader = None;
		unsafe {
			device.CreateComputeShader(
				std::slice::from_raw_parts(
					bytecode.GetBufferPointer().cast::<u8>(),
					bytecode.GetBufferSize(),
				),
				None,
				Some(&mut shader),
			)?;
		}

		let histogram_desc = D3D11_BUFFER_DESC {
			ByteWidth: (LUMINANCE_BINS * size_of::<u32>()) as u32,
			Usage: D3D11_USAGE_DEFAULT,
			BindFlags: D3D11_BIND_UNORDERED_ACCESS.0 as u32,
			..Default::default()
		};
		let mut histogram = None;
		unsafe {
			device.CreateBuffer(&histogram_desc, None, Some(&mut histogram))?;
		}
		let histogram = histogram.ok_or_else(null_interface)?;

		let mut histogram_view = None;
		unsafe {
			device.CreateUnorderedAccessView(
				&histogram,
				Some(&D3D11_UNORDERED_ACCESS_VIEW_DESC {
					Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT,
					ViewDimension: D3D11_UAV_DIMENSION_BUFFER,
					Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
						Buffer: D3D11_BUFFER_UAV {
							FirstElement: 0,
							NumElements: LUMINANCE_BINS as u32,
							Flags: 0,
						},
					},
				}),
				Some(&mut histogram_view),
			)?;
		}

		let mut constants = None;
		unsafe {
			device.CreateBuffer(
				&D3D11_BUFFER_DESC {
					ByteWidth: size_of::<LuminanceConstants>() as u32,
					Usage: D3D11_USAGE_DEFAULT,
					BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
					..Default::default()
				},
				None,
				Some(&mut constants),
			)?;
		}

		let mut slots = Vec::with_capacity(READBACK_SLOTS);
		for _ in 0..READBACK_SLOTS {
			let mut staging = None;
			unsafe {
				device.CreateBuffer(
					&D3D11_BUFFER_DESC {
						ByteWidth: histogram_desc.ByteWidth,
						Usage: D3D11_USAGE_STAGING,
						CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
						..Default::default()
					},
					None,
					Some(&mut staging),
				)?;
			}
			let mut query = None;
			unsafe {
				device.CreateQuery(
					&D3D11_QUERY_DESC {
						Query: D3D11_QUERY_EVENT,
						MiscFlags: 0,
					},
					Some(&mut query),
				)?;
			}
			slots.push(ReadbackSlot {
				staging: staging.ok_or_else(null_interface)?,
				query: query.ok_or_else(null_interface)?,
				sequence: None,
			});
		}

		Ok(Self {
			context: context.clone(),
			shader: shader.ok_or_else(null_interface)?,
			constants: constants.ok_or_else(null_interface)?,
			histogram,
			histogram_view: histogram_view.ok_or_else(null_interface)?,
			slots,
			next_slot: 0,
			next_sequence: 0,
			latest: None,
		})
	}

	pub fn submit(
		&mut self,
		color: &ID3D11ShaderResourceView,
		width: u32,
		height: u32,
	) -> Result<(), Error> {
		if width == 0 || height == 0 {
			return Err(Error::ZeroSize);
		}
		self.collect()?;
		let slot_index = (0..self.slots.len())
			.map(|offset| (self.next_slot + offset) % self.slots.len())
			.find(|index| self.slots[*index].sequence.is_none())
			.ok_or(Error::ReadbackQueueFull)?;
		self.next_slot = (slot_index + 1) % self.slots.len();
		self.next_sequence = self.next_sequence.wrapping_add(1);
		let sequence = self.next_sequence;
		let sample_stride = width.max(height).div_ceil(LUMINANCE_GRID_LIMIT).max(1);
		let sample_count = [
			width.div_ceil(sample_stride),
			height.div_ceil(sample_stride),
		];
		let constants = LuminanceConstants {
			source_size: [width, height],
			sample_stride,
			padding: 0,
		};
		let shader_resources = [Some(color.clone())];
		let output = [Some(self.histogram_view.clone())];
		let constant_buffers = [Some(self.constants.clone())];
		let slot = &self.slots[slot_index];

		unsafe {
			self.context
				.ClearUnorderedAccessViewUint(&self.histogram_view, &[0; 4]);
			self.context.UpdateSubresource(
				&self.constants,
				0,
				None,
				(&constants as *const LuminanceConstants).cast::<c_void>(),
				0,
				0,
			);
			self.context.CSSetShader(&self.shader, None);
			self.context
				.CSSetConstantBuffers(0, Some(&constant_buffers));
			self.context
				.CSSetShaderResources(0, Some(&shader_resources));
			self.context
				.CSSetUnorderedAccessViews(0, 1, Some(output.as_ptr()), None);
			self.context.Dispatch(
				sample_count[0].div_ceil(THREAD_GROUP_SIZE),
				sample_count[1].div_ceil(THREAD_GROUP_SIZE),
				1,
			);
			self.clear_bindings();
			self.context.CopyResource(&slot.staging, &self.histogram);
			self.context.End(&slot.query);
		}
		self.slots[slot_index].sequence = Some(sequence);
		Ok(())
	}

	pub fn try_read(&mut self) -> Result<Option<LuminanceMeasurement>, Error> {
		self.collect()
	}

	pub fn latest_measurement(&self) -> Option<LuminanceMeasurement> {
		self.latest
	}

	pub fn pending_samples(&self) -> usize {
		self.slots
			.iter()
			.filter(|slot| slot.sequence.is_some())
			.count()
	}

	fn collect(&mut self) -> Result<Option<LuminanceMeasurement>, Error> {
		let mut completed = None;
		for slot in &mut self.slots {
			let Some(sequence) = slot.sequence else {
				continue;
			};
			if !query_complete(&self.context, &slot.query)? {
				continue;
			}
			slot.sequence = None;
			let measurement = read_histogram(&self.context, &slot.staging)?;
			if let Some(measurement) = measurement {
				let measurement = LuminanceMeasurement {
					sequence,
					..measurement
				};
				if completed.is_none_or(|current: LuminanceMeasurement| {
					measurement.sequence > current.sequence
				}) {
					completed = Some(measurement);
				}
				if self
					.latest
					.is_none_or(|current| measurement.sequence > current.sequence)
				{
					self.latest = Some(measurement);
				}
			}
		}
		Ok(completed)
	}

	unsafe fn clear_bindings(&self) {
		self.context.CSSetShaderResources(0, Some(&[None]));
		self.context
			.CSSetUnorderedAccessViews(0, 1, Some([None].as_ptr()), None);
		self.context.CSSetConstantBuffers(0, Some(&[None]));
		self.context.CSSetShader(None, None);
	}
}

fn query_complete(context: &ID3D11DeviceContext, query: &ID3D11Query) -> Result<bool, Error> {
	let result =
		unsafe { context.GetData(query, None, 0, D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32) };
	match result {
		Ok(()) => Ok(true),
		Err(error) if error.code() == S_FALSE => Ok(false),
		Err(error) => Err(error.into()),
	}
}

fn read_histogram(
	context: &ID3D11DeviceContext,
	staging: &ID3D11Buffer,
) -> Result<Option<LuminanceMeasurement>, Error> {
	let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
	unsafe {
		context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
		let measurement = if mapped.pData.is_null() {
			Err(null_interface())
		} else {
			let histogram = std::slice::from_raw_parts(mapped.pData.cast::<u32>(), LUMINANCE_BINS);
			Ok(summarize_histogram(histogram))
		};
		context.Unmap(staging, 0);
		measurement
	}
}

fn summarize_histogram(histogram: &[u32]) -> Option<LuminanceMeasurement> {
	let samples = histogram.iter().map(|count| *count as u64).sum::<u64>();
	if samples == 0 {
		return None;
	}
	let weighted_log_luminance = histogram
		.iter()
		.enumerate()
		.map(|(bin, count)| {
			let log_luminance = MIN_LOG_LUMINANCE as f64
				+ (bin as f64 / (LUMINANCE_BINS - 1) as f64)
					* (MAX_LOG_LUMINANCE - MIN_LOG_LUMINANCE) as f64;
			log_luminance * *count as f64
		})
		.sum::<f64>()
		/ samples as f64;
	let average_log2_luminance = weighted_log_luminance as f32;
	Some(LuminanceMeasurement {
		sequence: 0,
		samples,
		average_log2_luminance,
		geometric_mean_luminance: average_log2_luminance.exp2(),
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn motion_vector_shader_compiles() {
		compile_shader(MOTION_VECTOR_SHADER, s!("motion_vectors.hlsl"))
			.expect("motion-vector HLSL");
	}

	#[test]
	fn luminance_shader_compiles() {
		compile_shader(LUMINANCE_SHADER, s!("luminance.hlsl")).expect("luminance HLSL");
	}

	#[test]
	fn histogram_summarizes_log_luminance() {
		let mut histogram = [0u32; LUMINANCE_BINS];
		histogram[128] = 3;
		histogram[LUMINANCE_BINS - 1] = 1;
		let measurement = summarize_histogram(&histogram).expect("nonempty histogram");
		assert_eq!(measurement.samples, 4);
		let expected = (3.0 * (128.0 / 255.0 * 32.0 - 16.0) + 16.0) / 4.0;
		assert!((measurement.average_log2_luminance - expected).abs() < 1e-6);
		assert!((measurement.geometric_mean_luminance - expected.exp2()).abs() < 1e-5);
		assert!(summarize_histogram(&[0; LUMINANCE_BINS]).is_none());
	}
}
