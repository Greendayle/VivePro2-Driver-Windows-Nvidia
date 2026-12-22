#include <windows.h>

#include <chrono>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

namespace {

struct HmdMatrix34_t {
	float m[3][4];
};

struct HmdVector3_t {
	float v[3];
};

struct TrackedDevicePose_t {
	HmdMatrix34_t mDeviceToAbsoluteTracking;
	HmdVector3_t vVelocity;
	HmdVector3_t vAngularVelocity;
	int eTrackingResult;
	bool bPoseIsValid;
	bool bDeviceIsConnected;
};

struct CompositorFrameTiming {
	uint32_t size;
	uint32_t frameIndex;
	uint32_t numFramePresents;
	uint32_t numMisPresented;
	uint32_t numDroppedFrames;
	uint32_t reprojectionFlags;
	double systemTimeInSeconds;
	float preSubmitGpuMs;
	float postSubmitGpuMs;
	float totalRenderGpuMs;
	float compositorRenderGpuMs;
	float compositorRenderCpuMs;
	float compositorIdleCpuMs;
	float clientFrameIntervalMs;
	float presentCallCpuMs;
	float waitForPresentCpuMs;
	float submitFrameMs;
	float waitGetPosesCalledMs;
	float newPosesReadyMs;
	float newFrameReadyMs;
	float compositorUpdateStartMs;
	float compositorUpdateEndMs;
	float compositorRenderStartMs;
	TrackedDevicePose_t hmdPose;
	uint32_t numVSyncsReadyForUse;
	uint32_t numVSyncsToFirstView;
	float transferLatencyMs;
};

static_assert(sizeof(TrackedDevicePose_t) == 80);
static_assert(sizeof(CompositorFrameTiming) == 192);

using InitFn = uint32_t(__cdecl*)(int*, int, const char*);
using ShutdownFn = void(__cdecl*)();
using GetInterfaceFn = void*(__cdecl*)(const char*, int*);
using IsVersionValidFn = bool(__cdecl*)(const char*);
using GetFrameTimingsFn = uint32_t(__fastcall*)(void*, CompositorFrameTiming*, uint32_t);

template <typename T>
T GetExport(HMODULE module, const char* name) {
	return reinterpret_cast<T>(GetProcAddress(module, name));
}

void WriteRow(std::ofstream& output, const CompositorFrameTiming& frame) {
	output << frame.frameIndex << ','
		<< frame.numFramePresents << ','
		<< frame.numMisPresented << ','
		<< frame.numDroppedFrames << ','
		<< frame.reprojectionFlags << ','
		<< std::setprecision(17) << frame.systemTimeInSeconds << ','
		<< std::setprecision(9)
		<< frame.preSubmitGpuMs << ','
		<< frame.postSubmitGpuMs << ','
		<< frame.totalRenderGpuMs << ','
		<< frame.compositorRenderGpuMs << ','
		<< frame.compositorRenderCpuMs << ','
		<< frame.compositorIdleCpuMs << ','
		<< frame.clientFrameIntervalMs << ','
		<< frame.presentCallCpuMs << ','
		<< frame.waitForPresentCpuMs << ','
		<< frame.submitFrameMs << ','
		<< frame.waitGetPosesCalledMs << ','
		<< frame.newPosesReadyMs << ','
		<< frame.newFrameReadyMs << ','
		<< frame.compositorUpdateStartMs << ','
		<< frame.compositorUpdateEndMs << ','
		<< frame.compositorRenderStartMs << ','
		<< frame.numVSyncsReadyForUse << ','
		<< frame.numVSyncsToFirstView << ','
		<< frame.transferLatencyMs << ','
		<< frame.hmdPose.mDeviceToAbsoluteTracking.m[0][3] << ','
		<< frame.hmdPose.mDeviceToAbsoluteTracking.m[1][3] << ','
		<< frame.hmdPose.mDeviceToAbsoluteTracking.m[2][3] << ','
		<< frame.hmdPose.vVelocity.v[0] << ','
		<< frame.hmdPose.vVelocity.v[1] << ','
		<< frame.hmdPose.vVelocity.v[2] << ','
		<< frame.hmdPose.vAngularVelocity.v[0] << ','
		<< frame.hmdPose.vAngularVelocity.v[1] << ','
		<< frame.hmdPose.vAngularVelocity.v[2] << ','
		<< frame.hmdPose.eTrackingResult << ','
		<< frame.hmdPose.bPoseIsValid << '\n';
}

} // namespace

int main(int argc, char** argv) {
	std::cout << std::unitbuf;
	int seconds = 60;
	std::filesystem::path outputPath = "frame-timings.csv";
	for (int i = 1; i < argc; ++i) {
		const std::string argument = argv[i];
		if (argument == "--seconds" && i + 1 < argc) {
			seconds = std::stoi(argv[++i]);
		} else if (argument == "--output" && i + 1 < argc) {
			outputPath = argv[++i];
		} else {
			std::cerr << "Usage: frame-timing-probe [--seconds N] [--output PATH]\n";
			return 2;
		}
	}

	SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
	const wchar_t* libraryPath = L"C:\\Program Files (x86)\\Steam\\steamapps\\common\\SteamVR\\bin\\win64\\openvr_api.dll";
	HMODULE library = LoadLibraryExW(libraryPath, nullptr, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
	if (library == nullptr) {
		std::cerr << "LoadLibraryExW failed: " << GetLastError() << '\n';
		return 3;
	}
	const auto init = GetExport<InitFn>(library, "VR_InitInternal2");
	const auto shutdown = GetExport<ShutdownFn>(library, "VR_ShutdownInternal");
	const auto getInterface = GetExport<GetInterfaceFn>(library, "VR_GetGenericInterface");
	const auto isVersionValid = GetExport<IsVersionValidFn>(library, "VR_IsInterfaceVersionValid");
	if (init == nullptr || shutdown == nullptr || getInterface == nullptr || isVersionValid == nullptr) {
		std::cerr << "Required OpenVR exports are missing\n";
		FreeLibrary(library);
		return 4;
	}

	int error = 0;
	std::cout << "Initializing OpenVR background client\n";
	init(&error, 3, nullptr);
	if (error != 0) {
		std::cerr << "VR_InitInternal2 failed: " << error << '\n';
		FreeLibrary(library);
		return 5;
	}

	void* compositor = nullptr;
	const std::string interfaceName = "IVRCompositor_029";
	if (isVersionValid(interfaceName.c_str())) {
		compositor = getInterface(interfaceName.c_str(), &error);
		if (compositor != nullptr) {
			std::cout << "Using " << interfaceName << '\n';
		}
	}
	if (compositor == nullptr) {
		std::cerr << "No supported IVRCompositor interface, error " << error << '\n';
		shutdown();
		FreeLibrary(library);
		return 6;
	}

	std::ofstream output(outputPath, std::ios::trunc);
	if (!output) {
		std::cerr << "Could not open output file\n";
		shutdown();
		FreeLibrary(library);
		return 7;
	}
	output << "frame,presents,mispresented,dropped,reprojection_flags,system_time_s,pre_submit_gpu_ms,post_submit_gpu_ms,total_render_gpu_ms,compositor_gpu_ms,compositor_cpu_ms,compositor_idle_cpu_ms,client_interval_ms,present_call_cpu_ms,wait_for_present_cpu_ms,submit_frame_ms,wait_get_poses_called_ms,new_poses_ready_ms,new_frame_ready_ms,compositor_update_start_ms,compositor_update_end_ms,compositor_render_start_ms,num_vsyncs_ready_for_use,num_vsyncs_to_first_view,transfer_latency_ms,position_x,position_y,position_z,velocity_x,velocity_y,velocity_z,angular_velocity_x,angular_velocity_y,angular_velocity_z,tracking_result,pose_valid\n";

	void** vtable = *reinterpret_cast<void***>(compositor);
	const auto getFrameTimings = reinterpret_cast<GetFrameTimingsFn>(vtable[11]);
	std::cout << "GetFrameTimings at slot 11: " << vtable[11] << ", struct size " << sizeof(CompositorFrameTiming) << '\n';
	uint32_t lastFrame = 0;
	uint64_t written = 0;
	const auto start = std::chrono::steady_clock::now();
	auto lastReport = start;
	while (std::chrono::duration_cast<std::chrono::seconds>(std::chrono::steady_clock::now() - start).count() < seconds) {
		std::vector<CompositorFrameTiming> frames(128);
		frames[0].size = sizeof(CompositorFrameTiming);
		if (written == 0) {
			std::cout << "Calling GetFrameTimings\n";
		}
		const uint32_t count = getFrameTimings(compositor, frames.data(), static_cast<uint32_t>(frames.size()));
		if (written == 0) {
			std::cout << "GetFrameTimings returned " << count << '\n';
		}
		for (uint32_t i = 0; i < count; ++i) {
			const auto& frame = frames[i];
			if (frame.frameIndex <= lastFrame) {
				continue;
			}
			lastFrame = frame.frameIndex;
			WriteRow(output, frame);
			++written;
		}
		const auto now = std::chrono::steady_clock::now();
		if (now - lastReport >= std::chrono::seconds(1)) {
			output.flush();
			if (written != 0 && count != 0) {
				const auto& frame = frames[count - 1];
				std::cout << "frame " << lastFrame << ": total GPU " << frame.totalRenderGpuMs
					<< " ms, compositor GPU " << frame.compositorRenderGpuMs
					<< " ms, present " << frame.presentCallCpuMs
					<< " ms, wait-for-present " << frame.waitForPresentCpuMs
					<< " ms, submit " << frame.submitFrameMs
					<< " ms, transfer " << frame.transferLatencyMs
					<< " ms, dropped " << frame.numDroppedFrames << '\n';
			} else {
				std::cout << "Waiting for compositor frame timings...\n";
			}
			lastReport = now;
		}
		std::this_thread::sleep_for(std::chrono::milliseconds(50));
	}

	output.flush();
	std::cout << "Wrote " << written << " frames to " << std::filesystem::absolute(outputPath) << '\n';
	shutdown();
	FreeLibrary(library);
	return 0;
}
