#[cfg(test)]
pub const FIRST: usize = 0;
pub const GRAB: usize = 1;
pub const CONVERT: usize = 2;
pub const WRITE: usize = 3;
pub const FINISH: usize = 4;
pub const COMPARE: usize = 5;

#[cfg(test)]
#[derive(Default, Debug)]
pub struct Stats {
    pub timings: [Vec<u64>; 6],
    pub frames: u64,
    pub late: u64,
    pub unchanged: u64,
}
#[cfg(test)]
thread_local! { pub static STATS:std::cell::RefCell<Stats>=std::cell::RefCell::default(); }

#[cfg(test)]
pub struct Timer(usize, std::time::Instant);
#[cfg(test)]
impl Drop for Timer {
    fn drop(&mut self) {
        STATS.with(|v| v.borrow_mut().timings[self.0].push(self.1.elapsed().as_micros() as u64))
    }
}
#[cfg(test)]
pub fn timer(i: usize) -> Timer {
    Timer(i, std::time::Instant::now())
}
#[cfg(not(test))]
pub struct Timer;
#[cfg(not(test))]
#[inline(always)]
pub fn timer(_: usize) -> Timer {
    Timer
}
#[cfg(test)]
pub fn frame(late: bool, still: bool) {
    STATS.with(|v| {
        let mut s = v.borrow_mut();
        s.frames += 1;
        s.late += late as u64;
        s.unchanged += still as u64;
    });
}
#[cfg(not(test))]
#[inline(always)]
pub fn frame(_: bool, _: bool) {}
