#[derive(Clone, Copy, Debug)]
pub struct Mat4(pub [[f32; 4]; 4]);

impl Mat4 {
	pub const IDENTITY: Self = Self([
		[1.0, 0.0, 0.0, 0.0],
		[0.0, 1.0, 0.0, 0.0],
		[0.0, 0.0, 1.0, 0.0],
		[0.0, 0.0, 0.0, 1.0],
	]);

	pub fn translation(x: f32, y: f32, z: f32) -> Self {
		let mut out = Self::IDENTITY;
		out.0[0][3] = x;
		out.0[1][3] = y;
		out.0[2][3] = z;
		out
	}

	pub fn mul(self, rhs: Self) -> Self {
		let mut out = [[0.0; 4]; 4];
		for (row, values) in out.iter_mut().enumerate() {
			for (column, value) in values.iter_mut().enumerate() {
				*value = (0..4).map(|i| self.0[row][i] * rhs.0[i][column]).sum();
			}
		}
		Self(out)
	}

	pub fn transform(self, v: [f32; 4]) -> [f32; 4] {
		let mut out = [0.0; 4];
		for (row, value) in out.iter_mut().enumerate() {
			*value = (0..4).map(|column| self.0[row][column] * v[column]).sum();
		}
		out
	}

	pub fn project(self, v: [f32; 4]) -> Option<[f32; 3]> {
		let out = self.transform(v);
		if !out[3].is_finite() || out[3] <= 0.0 {
			return None;
		}
		let projected = [out[0] / out[3], out[1] / out[3], out[2] / out[3]];
		projected.iter().all(|v| v.is_finite()).then_some(projected)
	}
}
