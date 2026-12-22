use std::ffi::c_void;

use cppvtbl::{impl_vtables, HasVtable, VtableRef, WithVtables};

use crate::openvr::{
	DriverDirectMode_FrameTiming, DriverDirectMode_SubmitLayerPerEye_t,
	DriverDirectMode_SwapTextureSetDesc_t, DriverDirectMode_SwapTextureSet_t,
	DriverDirectMode_Throttling_t, IVRDriverDirectModeComponent,
	IVRDriverDirectModeComponentVtable, SharedTextureHandle_t,
};

#[impl_vtables(IVRDriverDirectModeComponent)]
pub struct DirectModeAdapter {
	real: &'static VtableRef<IVRDriverDirectModeComponentVtable>,
}

impl DirectModeAdapter {
	pub fn wrap(real: *mut c_void) -> *mut c_void {
		if real.is_null() {
			return real;
		}
		let adapter = Box::leak(Box::new(WithVtables::new(Self {
			real: unsafe { VtableRef::from_raw(real.cast()) },
		})));
		VtableRef::into_raw_mut(HasVtable::<IVRDriverDirectModeComponentVtable>::get_mut(
			adapter,
		)) as *mut c_void
	}
}

impl IVRDriverDirectModeComponent for DirectModeAdapter {
	fn CreateSwapTextureSet(
		&self,
		unPid: u32,
		pSwapTextureSetDesc: *const DriverDirectMode_SwapTextureSetDesc_t,
		pOutSwapTextureSet: *mut DriverDirectMode_SwapTextureSet_t,
	) {
		self.real
			.CreateSwapTextureSet(unPid, pSwapTextureSetDesc, pOutSwapTextureSet);
	}

	fn DestroySwapTextureSet(&self, sharedTextureHandle: SharedTextureHandle_t) {
		self.real.DestroySwapTextureSet(sharedTextureHandle);
	}

	fn DestroyAllSwapTextureSets(&self, unPid: u32) {
		self.real.DestroyAllSwapTextureSets(unPid);
	}

	fn GetNextSwapTextureSetIndex(
		&self,
		sharedTextureHandles: *mut SharedTextureHandle_t,
		pIndices: *mut [u32; 2],
	) {
		self.real
			.GetNextSwapTextureSetIndex(sharedTextureHandles, pIndices);
	}

	fn SubmitLayer(&self, perEye: *const [DriverDirectMode_SubmitLayerPerEye_t; 2]) {
		self.real.SubmitLayer(perEye);
	}

	fn Present(&self, syncTexture: SharedTextureHandle_t) {
		self.real.Present(syncTexture);
	}

	fn PostPresent(&self, pThrottling: *const DriverDirectMode_Throttling_t) {
		self.real.PostPresent(pThrottling);
	}

	fn GetFrameTiming(&self, pFrameTiming: *mut DriverDirectMode_FrameTiming) {
		self.real.GetFrameTiming(pFrameTiming);
	}
}
