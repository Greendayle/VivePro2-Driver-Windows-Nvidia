use std::ffi::c_void;
use std::mem::size_of;

use windows::core::s;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32G32_FLOAT, DXGI_SAMPLE_DESC};

use crate::Mat4;

use super::{
	compile_shader_entry, null_interface, CompletionQuery, Error, MAX_THREAD_GROUPS,
	THREAD_GROUP_SIZE,
};

const MAX_HOLE_RADIUS: u32 = 16;

pub(super) const DEPTH_POSE_SHADER: &[u8] = br#"
Texture2D<float> sourceDepthTexture : register(t0);
Texture2D<float2> sourceMotion : register(t1);
RWTexture2D<float2> motion : register(u0);
RWBuffer<uint> targetDepth : register(u1);

cbuffer DepthPoseConstants : register(b0)
{
	row_major float4x4 renderedWorldFromClip;
	row_major float4x4 targetClipFromWorld;
	uint2 outputSize;
	uint maxHoleRadius;
	uint padding;
};

bool Finite(float value)
{
	return (asuint(value) & 0x7f800000u) != 0x7f800000u;
}

bool Project(float4x4 transform, float4 input, out float3 projected)
{
	float4 output = mul(transform, input);
	if (!Finite(output.w) || output.w <= 0.0f)
	{
		return false;
	}
	projected = output.xyz / output.w;
	return Finite(projected.x) && Finite(projected.y) && Finite(projected.z);
}

bool Reproject(
	uint2 sourcePixel,
	out float2 sourceUv,
	out float2 targetUv,
	out float targetClipDepth,
	out uint2 targetPixel
)
{
	float sourceDepth = sourceDepthTexture.Load(int3(sourcePixel, 0));
	if (!Finite(sourceDepth))
	{
		return false;
	}
	sourceUv = (float2(sourcePixel) + 0.5f) / float2(outputSize);
	float4 sourceClip = float4(
		sourceUv.x * 2.0f - 1.0f,
		1.0f - sourceUv.y * 2.0f,
		sourceDepth,
		1.0f
	);
	float3 world;
	float3 target;
	if (!Project(renderedWorldFromClip, sourceClip, world)
		|| !Project(targetClipFromWorld, float4(world, 1.0f), target)
		|| target.z < 0.0f || target.z > 1.0f)
	{
		return false;
	}
	targetUv = float2((target.x + 1.0f) * 0.5f, (1.0f - target.y) * 0.5f);
	if (any(targetUv < 0.0f) || any(targetUv > 1.0f))
	{
		return false;
	}
	int2 pixel = int2(round(targetUv * float2(outputSize) - 0.5f));
	if (any(pixel < 0) || any(pixel >= int2(outputSize)))
	{
		return false;
	}
	targetPixel = uint2(pixel);
	targetClipDepth = target.z;
	return true;
}

[numthreads(8, 8, 1)]
void DepthMin(uint3 threadId : SV_DispatchThreadID)
{
	if (threadId.x >= outputSize.x || threadId.y >= outputSize.y)
	{
		return;
	}
	float2 sourceUv;
	float2 targetUv;
	float targetClipDepth;
	uint2 targetPixel;
	if (Reproject(threadId.xy, sourceUv, targetUv, targetClipDepth, targetPixel))
	{
		uint index = targetPixel.y * outputSize.x + targetPixel.x;
		InterlockedMin(targetDepth[index], asuint(targetClipDepth));
	}
}

[numthreads(8, 8, 1)]
void WriteVectors(uint3 threadId : SV_DispatchThreadID)
{
	if (threadId.x >= outputSize.x || threadId.y >= outputSize.y)
	{
		return;
	}
	float2 sourceUv;
	float2 targetUv;
	float targetClipDepth;
	uint2 targetPixel;
	if (Reproject(threadId.xy, sourceUv, targetUv, targetClipDepth, targetPixel))
	{
		uint index = targetPixel.y * outputSize.x + targetPixel.x;
		if (targetDepth[index] == asuint(targetClipDepth))
		{
			motion[targetPixel] = sourceUv - targetUv;
		}
	}
}

[numthreads(8, 8, 1)]
void FillHoles(uint3 threadId : SV_DispatchThreadID)
{
	if (threadId.x >= outputSize.x || threadId.y >= outputSize.y)
	{
		return;
	}
	uint index = threadId.y * outputSize.x + threadId.x;
	if (targetDepth[index] != 0xffffffffu)
	{
		motion[threadId.xy] = sourceMotion.Load(int3(threadId.xy, 0));
		return;
	}

	bool found = false;
	uint bestDistance = 0xffffffffu;
	uint2 bestPixel = uint2(0, 0);
	for (uint radius = 1; radius <= maxHoleRadius; ++radius)
	{
		int r = int(radius);
		for (int dy = -r; dy <= r; ++dy)
		{
			for (int dx = -r; dx <= r; ++dx)
			{
				if (abs(dx) != r && abs(dy) != r)
				{
					continue;
				}
				int2 candidate = int2(threadId.xy) + int2(dx, dy);
				if (any(candidate < 0) || any(candidate >= int2(outputSize)))
				{
					continue;
				}
				uint2 candidatePixel = uint2(candidate);
				uint candidateIndex = candidatePixel.y * outputSize.x + candidatePixel.x;
				if (targetDepth[candidateIndex] == 0xffffffffu)
				{
					continue;
				}
				uint distance = uint(dx * dx + dy * dy);
				if (!found || distance < bestDistance)
				{
					found = true;
					bestDistance = distance;
					bestPixel = candidatePixel;
				}
			}
		}
		if (found)
		{
			break;
		}
	}
	if (found)
	{
		float2 bestUv = (float2(bestPixel) + 0.5f) / float2(outputSize);
		float2 sourceUv = bestUv + sourceMotion.Load(int3(bestPixel, 0));
		float2 targetUv = (float2(threadId.xy) + 0.5f) / float2(outputSize);
		motion[threadId.xy] = sourceUv - targetUv;
	}
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct DepthPoseConstants {
	rendered_world_from_clip: [[f32; 4]; 4],
	target_clip_from_world: [[f32; 4]; 4],
	output_size: [u32; 2],
	max_hole_radius: u32,
	padding: u32,
}

const _: [(); 144] = [(); size_of::<DepthPoseConstants>()];

#[derive(Clone, Copy)]
pub struct DepthPoseVectorInput<'a> {
	pub depth: &'a ID3D11ShaderResourceView,
	pub motion_vectors: &'a ID3D11UnorderedAccessView,
	pub target_depth: &'a ID3D11UnorderedAccessView,
	pub width: u32,
	pub height: u32,
	pub rendered_world_from_clip: Mat4,
	pub target_clip_from_world: Mat4,
	pub max_hole_radius: u32,
}

struct ScratchMotion {
	width: u32,
	height: u32,
	_texture: ID3D11Texture2D,
	srv: ID3D11ShaderResourceView,
	uav: ID3D11UnorderedAccessView,
}

pub struct D3d11DepthPoseVectorGenerator {
	device: ID3D11Device,
	context: ID3D11DeviceContext,
	depth_min_shader: ID3D11ComputeShader,
	write_vectors_shader: ID3D11ComputeShader,
	fill_holes_shader: ID3D11ComputeShader,
	constants: ID3D11Buffer,
	scratch: Option<ScratchMotion>,
	pub(super) completion: CompletionQuery,
}

impl D3d11DepthPoseVectorGenerator {
	pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self, Error> {
		Ok(Self {
			device: device.clone(),
			context: context.clone(),
			depth_min_shader: create_shader(device, s!("DepthMin"))?,
			write_vectors_shader: create_shader(device, s!("WriteVectors"))?,
			fill_holes_shader: create_shader(device, s!("FillHoles"))?,
			constants: create_constants(device)?,
			scratch: None,
			completion: CompletionQuery::new(device, context)?,
		})
	}

	pub fn generate(&mut self, input: DepthPoseVectorInput<'_>) -> Result<(), Error> {
		if input.width == 0 || input.height == 0 {
			return Err(Error::ZeroSize);
		}
		if input.max_hole_radius > MAX_HOLE_RADIUS {
			return Err(Error::HoleRadiusTooLarge);
		}
		let groups_x = input.width.div_ceil(THREAD_GROUP_SIZE);
		let groups_y = input.height.div_ceil(THREAD_GROUP_SIZE);
		if groups_x > MAX_THREAD_GROUPS || groups_y > MAX_THREAD_GROUPS {
			return Err(Error::TooManyThreadGroups);
		}

		let (scratch_srv, scratch_uav) = self.ensure_scratch(input.width, input.height)?;
		let constants = DepthPoseConstants {
			rendered_world_from_clip: input.rendered_world_from_clip.0,
			target_clip_from_world: input.target_clip_from_world.0,
			output_size: [input.width, input.height],
			max_hole_radius: input.max_hole_radius,
			padding: 0,
		};
		let depth_resources = [Some(input.depth.clone())];
		let final_resources = [Some(input.depth.clone()), Some(scratch_srv)];
		let scratch_outputs = [Some(scratch_uav), Some(input.target_depth.clone())];
		let final_outputs = [
			Some(input.motion_vectors.clone()),
			Some(input.target_depth.clone()),
		];
		let constant_buffers = [Some(self.constants.clone())];
		unsafe {
			self.context.UpdateSubresource(
				&self.constants,
				0,
				None,
				(&constants as *const DepthPoseConstants).cast::<c_void>(),
				0,
				0,
			);
			self.context
				.CSSetConstantBuffers(0, Some(&constant_buffers));
			self.context.CSSetShaderResources(0, Some(&depth_resources));
			self.context
				.CSSetUnorderedAccessViews(0, 2, Some(scratch_outputs.as_ptr()), None);
			self.context
				.ClearUnorderedAccessViewUint(input.target_depth, &[u32::MAX; 4]);
			self.context.ClearUnorderedAccessViewFloat(
				input.motion_vectors,
				&[f32::NAN, f32::NAN, 0.0, 0.0],
			);
			self.context.CSSetShader(&self.depth_min_shader, None);
			self.context.Dispatch(groups_x, groups_y, 1);
			self.context.CSSetShader(&self.write_vectors_shader, None);
			self.context.Dispatch(groups_x, groups_y, 1);
			self.context
				.CSSetUnorderedAccessViews(0, 2, Some([None, None].as_ptr()), None);
			self.context.CSSetShaderResources(0, Some(&final_resources));
			self.context
				.CSSetUnorderedAccessViews(0, 2, Some(final_outputs.as_ptr()), None);
			self.context.CSSetShader(&self.fill_holes_shader, None);
			self.context.Dispatch(groups_x, groups_y, 1);
			self.clear_bindings();
			self.completion.mark();
		}
		Ok(())
	}

	fn ensure_scratch(
		&mut self,
		width: u32,
		height: u32,
	) -> Result<(ID3D11ShaderResourceView, ID3D11UnorderedAccessView), Error> {
		if self
			.scratch
			.as_ref()
			.is_none_or(|scratch| scratch.width != width || scratch.height != height)
		{
			self.scratch = Some(create_scratch(&self.device, width, height)?);
		}
		let scratch = self.scratch.as_ref().expect("scratch initialized");
		Ok((scratch.srv.clone(), scratch.uav.clone()))
	}

	pub fn is_complete(&self) -> Result<bool, Error> {
		self.completion.is_complete()
	}

	unsafe fn clear_bindings(&self) {
		self.context.CSSetShaderResources(0, Some(&[None, None]));
		self.context
			.CSSetUnorderedAccessViews(0, 2, Some([None, None].as_ptr()), None);
		self.context.CSSetConstantBuffers(0, Some(&[None]));
		self.context.CSSetShader(None, None);
	}
}

fn create_scratch(device: &ID3D11Device, width: u32, height: u32) -> Result<ScratchMotion, Error> {
	let mut texture = None;
	unsafe {
		device.CreateTexture2D(
			&D3D11_TEXTURE2D_DESC {
				Width: width,
				Height: height,
				MipLevels: 1,
				ArraySize: 1,
				Format: DXGI_FORMAT_R32G32_FLOAT,
				SampleDesc: DXGI_SAMPLE_DESC {
					Count: 1,
					Quality: 0,
				},
				Usage: D3D11_USAGE_DEFAULT,
				BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32
					| D3D11_BIND_UNORDERED_ACCESS.0 as u32,
				..Default::default()
			},
			None,
			Some(&mut texture),
		)?;
	}
	let texture = texture.ok_or_else(null_interface)?;
	let mut srv = None;
	let mut uav = None;
	unsafe {
		device.CreateShaderResourceView(&texture, None, Some(&mut srv))?;
		device.CreateUnorderedAccessView(&texture, None, Some(&mut uav))?;
	}
	Ok(ScratchMotion {
		width,
		height,
		_texture: texture,
		srv: srv.ok_or_else(null_interface)?,
		uav: uav.ok_or_else(null_interface)?,
	})
}

fn create_shader(
	device: &ID3D11Device,
	entry: windows::core::PCSTR,
) -> Result<ID3D11ComputeShader, Error> {
	let bytecode = compile_shader_entry(DEPTH_POSE_SHADER, s!("depth_pose.hlsl"), entry)?;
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
	shader.ok_or_else(null_interface)
}

fn create_constants(device: &ID3D11Device) -> Result<ID3D11Buffer, Error> {
	let mut constants = None;
	unsafe {
		device.CreateBuffer(
			&D3D11_BUFFER_DESC {
				ByteWidth: size_of::<DepthPoseConstants>() as u32,
				Usage: D3D11_USAGE_DEFAULT,
				BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
				..Default::default()
			},
			None,
			Some(&mut constants),
		)?;
	}
	constants.ok_or_else(null_interface)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn depth_pose_shaders_compile() {
		for entry in [s!("DepthMin"), s!("WriteVectors"), s!("FillHoles")] {
			compile_shader_entry(DEPTH_POSE_SHADER, s!("depth_pose.hlsl"), entry)
				.expect("depth/pose HLSL");
		}
	}
}
