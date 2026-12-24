//! Resource usage of the running containers over the last hour, sampled
//! by the containers page (every few seconds while the window is shown).

use crate::api::Stats;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

/// How long samples are kept, in seconds.
pub const KEEP: f64 = 3600.0;

/// Seconds on a monotonic clock, shared by the samples and the charts.
pub fn now() -> f64 {
    gtk::glib::monotonic_time() as f64 / 1e6
}

/// Usage at one time; rates in bytes per second.
#[derive(Clone, Copy, Debug, Default)]
pub struct Point {
    pub t: f64,
    pub cpu: f64,
    pub mem: f64,
    pub net_rx: f64,
    pub net_tx: f64,
    pub disk_read: f64,
    pub disk_write: f64,
}

impl Point {
    fn add(&mut self, o: &Point) {
        self.cpu += o.cpu;
        self.mem += o.mem;
        self.net_rx += o.net_rx;
        self.net_tx += o.net_tx;
        self.disk_read += o.disk_read;
        self.disk_write += o.disk_write;
    }
}

struct Series {
    name: String,
    last: Option<(f64, Stats)>,
    points: VecDeque<Point>,
}

#[derive(Default)]
pub struct UsageHistory {
    containers: RefCell<HashMap<String, Series>>,
    totals: RefCell<VecDeque<Point>>,
    listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
}

fn prune(points: &mut VecDeque<Point>, t: f64) {
    while points.front().is_some_and(|p| t - p.t > KEEP) {
        points.pop_front();
    }
}

impl UsageHistory {
    /// Add one sample of each running container (`names`: id → name).
    pub fn record(&self, stats: &HashMap<String, Stats>, names: &HashMap<String, String>) {
        let t = now();
        let mut total = Point {
            t,
            ..Default::default()
        };
        {
            let mut containers = self.containers.borrow_mut();
            for (id, s) in stats {
                let series = containers.entry(id.clone()).or_insert_with(|| Series {
                    name: String::new(),
                    last: None,
                    points: VecDeque::new(),
                });
                if let Some(n) = names.get(id) {
                    series.name = n.clone();
                }
                // Counters are totals since the start: rates need two samples.
                let rate = |now: u64, before: u64, dt: f64| now.saturating_sub(before) as f64 / dt;
                let mut p = Point {
                    t,
                    cpu: s.cpu_percent,
                    mem: s.mem_usage as f64,
                    ..Default::default()
                };
                if let Some((lt, l)) = series.last {
                    let dt = (t - lt).max(0.5);
                    p.net_rx = rate(s.net_rx, l.net_rx, dt);
                    p.net_tx = rate(s.net_tx, l.net_tx, dt);
                    p.disk_read = rate(s.blk_read, l.blk_read, dt);
                    p.disk_write = rate(s.blk_write, l.blk_write, dt);
                }
                series.last = Some((t, *s));
                total.add(&p);
                series.points.push_back(p);
                prune(&mut series.points, t);
            }
            // Forget containers without samples for an hour.
            containers.retain(|id, s| {
                if !stats.contains_key(id) {
                    s.last = None;
                    prune(&mut s.points, t);
                }
                !s.points.is_empty()
            });
        }
        let mut totals = self.totals.borrow_mut();
        totals.push_back(total);
        prune(&mut totals, t);
        drop(totals);
        self.listeners.borrow_mut().retain(|f| f());
    }

    /// Call `f` after each sample, while it returns true.
    pub fn connect_updated(&self, f: impl Fn() -> bool + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    pub fn container(&self, id: &str) -> Vec<Point> {
        self.containers
            .borrow()
            .get(id)
            .map(|s| s.points.iter().copied().collect())
            .unwrap_or_default()
    }

    pub fn totals(&self) -> Vec<Point> {
        self.totals.borrow().iter().copied().collect()
    }

    /// (id, name, last point) of the containers in the last sample.
    pub fn latest(&self) -> Vec<(String, String, Point)> {
        let t = self.totals.borrow().back().map(|p| p.t);
        self.containers
            .borrow()
            .iter()
            .filter_map(|(id, s)| {
                let p = *s.points.back()?;
                (Some(p.t) == t).then(|| (id.clone(), s.name.clone(), p))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_and_totals() {
        let h = UsageHistory::default();
        let names = HashMap::from([("a".to_string(), "web".to_string())]);
        let s = |rx: u64, mem: u64| Stats {
            cpu_percent: 10.0,
            mem_usage: mem,
            net_rx: rx,
            ..Default::default()
        };
        h.record(&HashMap::from([("a".into(), s(1000, 100))]), &names);
        h.record(
            &HashMap::from([("a".into(), s(2000, 300)), ("b".into(), s(0, 50))]),
            &names,
        );
        let a = h.container("a");
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].net_rx, 0.0, "no rate from a single sample");
        // dt is at least half a second: at most 1000 B / 0.5 s.
        assert!(a[1].net_rx > 0.0 && a[1].net_rx <= 2000.0);
        let totals = h.totals();
        assert_eq!(totals.last().map(|p| p.mem), Some(350.0));
        let latest = h.latest();
        assert_eq!(latest.len(), 2);
        assert!(
            latest
                .iter()
                .any(|(id, name, _)| id == "a" && name == "web")
        );
        // Stopped containers leave the latest sample but keep their history.
        h.record(&HashMap::new(), &names);
        assert!(h.latest().is_empty());
        assert_eq!(h.container("a").len(), 2);
    }
}
