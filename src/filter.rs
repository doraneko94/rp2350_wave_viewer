use std::sync::atomic::Ordering;

use crate::data::Data;
use crate::params::ArcParams;

pub trait Filter<TI: Data, TO: Data>: Send {
    fn run(&mut self, value: TI, params: ArcParams) -> Option<TO>;
}

pub struct DecimationFilter {
    count: usize,
}

impl DecimationFilter {
    pub fn new() -> Self { Self { count: 0 } }
}

impl<T: Data> Filter<T, T> for DecimationFilter {
    fn run(&mut self, value: T, params: ArcParams) -> Option<T> {
        let decimation = params.param0.load(Ordering::Relaxed) as usize;
        if self.count >= decimation {
            self.count = 0;
            Some(value)
        } else {
            self.count += 1;
            None
        }
    }
}