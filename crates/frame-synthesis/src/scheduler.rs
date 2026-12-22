#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduledFrame {
	Application {
		display_time_ns: u64,
	},
	Synthesis {
		display_time_ns: u64,
		source_display_time_ns: u64,
	},
}

#[derive(Debug)]
pub struct RelaxedFrameScheduler {
	display_period_ns: u64,
	application_divisor: u32,
	next_application_time_ns: Option<u64>,
	last_application_time_ns: Option<u64>,
}

impl RelaxedFrameScheduler {
	pub fn new(display_period_ns: u64, application_divisor: u32) -> Self {
		assert!(display_period_ns > 0);
		assert!(application_divisor > 0);
		Self {
			display_period_ns,
			application_divisor,
			next_application_time_ns: None,
			last_application_time_ns: None,
		}
	}

	pub fn reset(&mut self) {
		self.next_application_time_ns = None;
		self.last_application_time_ns = None;
	}

	pub fn schedule(
		&mut self,
		display_time_ns: u64,
		history_discontinuity: bool,
	) -> ScheduledFrame {
		if history_discontinuity {
			self.reset();
		}
		let render = self.application_divisor == 1
			|| self
				.next_application_time_ns
				.is_none_or(|next| display_time_ns >= next);
		if render {
			self.last_application_time_ns = Some(display_time_ns);
			self.next_application_time_ns =
				Some(display_time_ns + self.display_period_ns * self.application_divisor as u64);
			ScheduledFrame::Application { display_time_ns }
		} else {
			ScheduledFrame::Synthesis {
				display_time_ns,
				source_display_time_ns: self
					.last_application_time_ns
					.expect("application frame sets history"),
			}
		}
	}
}
