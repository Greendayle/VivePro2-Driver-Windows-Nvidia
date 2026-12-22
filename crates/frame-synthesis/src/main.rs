use frame_synthesis::{
	synthesize, Image, Mat4, RelaxedFrameScheduler, ScheduledFrame, SynthesisInput,
};

fn pattern(width: u32, height: u32) -> Image<[f32; 4]> {
	let mut pixels = Vec::new();
	for y in 0..height {
		for x in 0..width {
			pixels.push([
				x as f32 / (width - 1) as f32,
				y as f32 / (height - 1) as f32,
				0.25,
				1.0,
			]);
		}
	}
	Image::from_vec(width, height, pixels).expect("valid pattern")
}

fn main() {
	const WIDTH: u32 = 16;
	const HEIGHT: u32 = 12;
	let color = pattern(WIDTH, HEIGHT);
	let depth = Image::from_element(WIDTH, HEIGHT, 0.5);
	let identity = SynthesisInput {
		color: &color,
		depth: Some(&depth),
		motion_vectors: None,
		rendered_world_from_clip: Mat4::IDENTITY,
		target_clip_from_world: Mat4::IDENTITY,
		motion_vector_scale: [1.0, 1.0],
		motion_vector_offset: [0.0, 0.0],
		max_hole_radius: 2,
	};
	let output = synthesize(identity).expect("identity synthesis");
	assert_eq!(output.stats.uncovered, 0);
	assert_eq!(output.stats.initially_covered, WIDTH * HEIGHT);
	assert_eq!(output.image.pixels(), color.pixels());
	println!("identity depth reprojection: {:?}", output.stats);

	let translated = synthesize(SynthesisInput {
		target_clip_from_world: Mat4::translation(2.0 / WIDTH as f32, 0.0, 0.0),
		..identity
	})
	.expect("translated synthesis");
	assert_eq!(translated.stats.uncovered, 0);
	for y in 0..HEIGHT {
		assert_eq!(translated.image.get(1, y), color.get(0, y));
	}
	println!("translated depth reprojection: {:?}", translated.stats);

	let vectors = Image::from_element(WIDTH, HEIGHT, [1.0 / WIDTH as f32, 0.0]);
	let vector_output = synthesize(SynthesisInput {
		motion_vectors: Some(&vectors),
		..identity
	})
	.expect("application vector synthesis");
	assert_eq!(vector_output.stats.uncovered, 0);
	for y in 0..HEIGHT {
		assert_eq!(vector_output.image.get(0, y), color.get(1, y));
	}
	println!("application motion vectors: {:?}", vector_output.stats);

	let period = 8_333_333;
	let mut scheduler = RelaxedFrameScheduler::new(period, 2);
	assert_eq!(
		scheduler.schedule(0, false),
		ScheduledFrame::Application { display_time_ns: 0 }
	);
	assert_eq!(
		scheduler.schedule(period, false),
		ScheduledFrame::Synthesis {
			display_time_ns: period,
			source_display_time_ns: 0,
		}
	);
	assert_eq!(
		scheduler.schedule(period * 2, false),
		ScheduledFrame::Application {
			display_time_ns: period * 2,
		}
	);
	assert_eq!(
		scheduler.schedule(period * 3, true),
		ScheduledFrame::Application {
			display_time_ns: period * 3,
		}
	);
	println!("relaxed scheduler: application/synthesis cadence and history reset passed");
}
