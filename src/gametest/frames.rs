//! How many frames does a game show? Windows' graphics kernel counts what every program presents, and tells
//! anyone who may look at the program at all. Nothing is loaded into the game and nothing in it is touched, so
//! programs against cheating have nothing to object to.
//!
//! The counter is read about every millisecond, which also shows how long each frame took, to within about a
//! millisecond. That is plenty to see stutter.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::System::Threading::*;

/// A graphics card has at most so many outputs that count separately.
const OUTPUTS: u32 = 8;
/// Nothing for so long: the game may have moved to another monitor or graphics card.
const SILENT: Duration = Duration::from_millis(700);

#[derive(Clone, Copy, PartialEq, Debug)]
struct Place {
    card: LUID,
    output: u32,
}

struct Counter {
    /// None = whatever is shown on the monitor.
    process: Option<HANDLE>,
    cards: Vec<LUID>,
}
unsafe impl Send for Counter {}

impl Drop for Counter {
    fn drop(&mut self) {
        if let Some(p) = self.process {
            unsafe {
                let _ = CloseHandle(p);
            }
        }
    }
}

impl Counter {
    fn new(pid: u32) -> Option<Counter> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let cards = (0..).map_while(|i| factory.EnumAdapters1(i).ok()).filter_map(|a| Some(a.GetDesc1().ok()?.AdapterLuid)).collect();
            Some(Counter { process: Some(OpenProcess(PROCESS_QUERY_INFORMATION, false, pid).ok()?), cards })
        }
    }

    /// Counts what a monitor shows, whoever it comes from. This needs no access to the game.
    fn of_monitor(number: u32) -> Option<(Counter, Place)> {
        unsafe {
            let mut open = D3DKMT_OPENADAPTERFROMGDIDISPLAYNAME { DeviceName: crate::capture::monitor_device(number)?, ..Default::default() };
            if D3DKMTOpenAdapterFromGdiDisplayName(&mut open).0 != 0 {
                return None;
            }
            let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: open.hAdapter });
            Some((Counter { process: None, cards: vec![open.AdapterLuid] }, Place { card: open.AdapterLuid, output: open.VidPnSourceId }))
        }
    }

    fn read(&self, p: Place) -> Option<u32> {
        unsafe {
            let mut q: D3DKMT_QUERYSTATISTICS = std::mem::zeroed();
            q.AdapterLuid = p.card;
            match self.process {
                Some(process) => {
                    q.Type = D3DKMT_QUERYSTATISTICS_PROCESS_VIDPNSOURCE;
                    q.hProcess = process;
                    q.Anonymous.QueryProcessVidPnSource.VidPnSourceId = p.output;
                }
                None => {
                    q.Type = D3DKMT_QUERYSTATISTICS_VIDPNSOURCE;
                    q.Anonymous.QueryVidPnSource.VidPnSourceId = p.output;
                }
            }
            // (The answer is written into the same structure, although the parameter looks read-only.)
            let q = &mut q as *mut _;
            let done = D3DKMTQueryStatistics(q).0 == 0;
            done.then(|| match self.process {
                Some(_) => (*q).QueryResult.ProcessVidPnSourceInformation.Frame,
                None => (*q).QueryResult.VidPnSourceInformation.GlobalInformation.Frame,
            })
        }
    }

    fn all(&self) -> Vec<(Place, u32)> {
        let places = self.cards.iter().flat_map(|&card| (0..OUTPUTS).map(move |output| Place { card, output }));
        places.filter_map(|p| Some((p, self.read(p)?))).collect()
    }

    /// Where the most frames arrive within this time.
    fn busiest(&self, time: Duration) -> Option<Place> {
        let before = self.all();
        std::thread::sleep(time);
        let grown = before.iter().filter_map(|&(p, n)| Some((self.read(p)?.wrapping_sub(n), p)));
        grown.filter(|g| g.0 > 0).max_by_key(|g| g.0).map(|g| g.1)
    }
}

/// When how many frames came: milliseconds since the start of the watch.
type Arrivals = Vec<(f64, u32)>;

/// Watches a program's frames until it is dropped.
pub struct Watch {
    began: Instant,
    arrivals: Arc<Mutex<Arrivals>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    /// None = the program doesn't let anyone look, or shows nothing.
    pub fn start(pid: u32) -> Option<Watch> {
        let counter = Counter::new(pid)?;
        let place = counter.busiest(Duration::from_millis(600))?;
        Self::run(counter, place)
    }

    /// For games that don't let anyone look: everything the monitor shows. A game that fills it is all there is.
    pub fn start_monitor(number: u32) -> Option<Watch> {
        let (counter, place) = Counter::of_monitor(number)?;
        let before = counter.read(place)?;
        std::thread::sleep(Duration::from_millis(600));
        (counter.read(place)? != before).then(|| Self::run(counter, place))?
    }

    fn run(counter: Counter, place: Place) -> Option<Watch> {
        let (began, arrivals, stop) = (Instant::now(), Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        let (a, s) = (arrivals.clone(), stop.clone());
        let thread = std::thread::Builder::new().name("frame counter".into()).spawn(move || watch(counter, place, began, &a, &s)).ok()?;
        Some(Watch { began, arrivals, stop, thread: Some(thread) })
    }

    pub fn now(&self) -> f64 {
        self.began.elapsed().as_secs_f64() * 1000.0
    }

    /// The time from each frame to the next between two moments.
    pub fn times(&self, from: f64, to: f64) -> Vec<f32> {
        times(&self.arrivals.lock().unwrap(), from, to)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn watch(counter: Counter, mut place: Place, began: Instant, arrivals: &Mutex<Arrivals>, stop: &AtomicBool) {
    // An ordinary sleep takes 15 ms and more.
    let timer = unsafe { CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) }.ok();
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST); // late looks would look like stutter
    }
    let mut last = counter.read(place);
    let mut seen = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        match timer {
            Some(t) => unsafe {
                let due = -9_000i64; // 0.9 ms
                let _ = SetWaitableTimer(t, &due, 0, None, None, false);
                WaitForSingleObject(t, 100);
            },
            None => std::thread::sleep(Duration::from_millis(1)),
        }
        let now = counter.read(place);
        let new = match (last, now) {
            (Some(a), Some(b)) => b.wrapping_sub(a),
            _ => 0,
        };
        last = now.or(last);
        if new > 0 && new < 1000 {
            seen = Instant::now();
            arrivals.lock().unwrap().push((began.elapsed().as_secs_f64() * 1000.0, new));
        } else if counter.process.is_some() && seen.elapsed() > SILENT {
            if let Some(p) = counter.busiest(Duration::from_millis(100)) {
                place = p;
            }
            last = counter.read(place);
            seen = Instant::now();
        }
    }
    if let Some(t) = timer {
        unsafe {
            let _ = CloseHandle(t);
        }
    }
}

fn times(arrivals: &[(f64, u32)], from: f64, to: f64) -> Vec<f32> {
    let inside: Vec<_> = arrivals.iter().filter(|a| (from..to).contains(&a.0)).collect();
    // Frames that came together share the time since the ones before.
    inside.windows(2).flat_map(|w| (0..w[1].1).map(|_| ((w[1].0 - w[0].0) / w[1].1 as f64) as f32)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_that_came_together_share_their_time() {
        let arrivals = [(0.0, 5), (10.0, 1), (20.0, 2), (35.0, 1), (90.0, 1)];
        assert_eq!(times(&arrivals, 5.0, 50.0), [5.0, 5.0, 15.0]);
        assert!(times(&arrivals, 100.0, 200.0).is_empty());
    }

    #[test]
    fn a_program_without_a_picture_has_no_frames() {
        assert!(Watch::start(std::process::id()).is_none());
        assert!(Watch::start(0).is_none());
    }
}
