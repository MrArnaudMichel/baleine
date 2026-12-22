//! Live resource charts for a container, drawn with Cairo.

use super::history::{self, Point};
use super::{Ctx, widgets};
use crate::api::{self, Stats};
use crate::format;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

/// Time shown by the live charts, in seconds.
const LIVE_SPAN: f64 = 90.0;
/// A gap longer than this (window hidden, engine away) breaks the line.
const GAP: f64 = 20.0;

type SeriesData = VecDeque<(f64, f64)>;

/// A small area chart with up to two series.
pub struct Chart {
    pub widget: gtk::Box,
    area: gtk::DrawingArea,
    value: gtk::Label,
    data: Rc<RefCell<(SeriesData, SeriesData)>>,
    /// Seconds shown, ending now.
    span: Rc<Cell<f64>>,
}

impl Chart {
    pub fn new(
        title: &str,
        two_series: bool,
        legend: (&str, &str),
        fixed_max: Option<f64>,
    ) -> Rc<Self> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 6);
        widget.add_css_class("card");
        widget.set_hexpand(true);
        let head = widgets::hbox(8);
        head.set_margin_top(12);
        head.set_margin_start(14);
        head.set_margin_end(14);
        let t = widgets::heading(title);
        t.set_hexpand(true);
        let value = gtk::Label::new(Some("—"));
        value.add_css_class("numeric");
        head.append(&t);
        head.append(&value);
        widget.append(&head);
        if two_series {
            let lg = widgets::hbox(12);
            lg.set_margin_start(14);
            let a = widgets::dim_label(&format!("● {}", legend.0));
            a.add_css_class("accent");
            let b = widgets::dim_label(&format!("● {}", legend.1));
            b.add_css_class("warning");
            lg.append(&a);
            lg.append(&b);
            widget.append(&lg);
        }
        let area = gtk::DrawingArea::new();
        area.add_css_class("chart");
        area.set_content_height(150);
        area.set_margin_start(10);
        area.set_margin_end(10);
        area.set_margin_bottom(10);
        widget.append(&area);

        let data: Rc<RefCell<(SeriesData, SeriesData)>> = Default::default();
        let span = Rc::new(Cell::new(LIVE_SPAN));
        let d = data.clone();
        let sp = span.clone();
        area.set_draw_func(move |area, cr, w, h| {
            let (w, h) = (w as f64, h as f64);
            let fg = area.color();
            let accent = adw::StyleManager::default().accent_color_rgba();
            let warn = gtk::gdk::RGBA::new(0.9, 0.6, 0.04, 1.0);
            // Grid
            cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.08);
            cr.set_line_width(1.0);
            for i in 0..=4 {
                let y = (h - 1.0) * i as f64 / 4.0 + 0.5;
                cr.move_to(0.0, y);
                cr.line_to(w, y);
            }
            let _ = cr.stroke();
            let data = d.borrow();
            let span = sp.get();
            let end = history::now();
            let visible = |v: &&(f64, f64)| end - v.0 <= span;
            let max = fixed_max.unwrap_or_else(|| {
                data.0
                    .iter()
                    .chain(data.1.iter())
                    .filter(visible)
                    .map(|v| v.1)
                    .fold(0.0f64, f64::max)
                    .max(1e-9)
                    * 1.15
            });
            let x = |t: f64| w - (end - t) / span * w;
            let y = |v: f64| h - 2.0 - (v / max).clamp(0.0, 1.0) * (h - 6.0);
            let draw = |series: &SeriesData, c: &gtk::gdk::RGBA| {
                // Runs of points without long gaps.
                let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
                let mut last_t = f64::NEG_INFINITY;
                for &(t, v) in series.iter().filter(|p| end - p.0 <= span * 1.05) {
                    if t - last_t > GAP || runs.is_empty() {
                        runs.push(Vec::new());
                    }
                    if let Some(r) = runs.last_mut() {
                        r.push((t, v));
                    }
                    last_t = t;
                }
                for run in runs.iter().filter(|r| r.len() >= 2) {
                    let (first, last) = (run[0], run[run.len() - 1]);
                    cr.move_to(x(first.0), h);
                    for &(t, v) in run {
                        cr.line_to(x(t), y(v));
                    }
                    cr.line_to(x(last.0), h);
                    cr.close_path();
                    cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 0.18);
                    let _ = cr.fill();
                    for (i, &(t, v)) in run.iter().enumerate() {
                        if i == 0 {
                            cr.move_to(x(t), y(v));
                        } else {
                            cr.line_to(x(t), y(v));
                        }
                    }
                    cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 1.0);
                    cr.set_line_width(if span > 300.0 { 1.5 } else { 2.0 });
                    let _ = cr.stroke();
                }
            };
            draw(&data.0, &accent);
            draw(&data.1, &warn);
        });
        Rc::new(Self {
            widget,
            area,
            value,
            data,
            span,
        })
    }

    /// Add a live value, now.
    pub fn push(&self, a: f64, b: Option<f64>, label: &str) {
        let t = history::now();
        {
            let mut d = self.data.borrow_mut();
            d.0.push_back((t, a));
            if let Some(b) = b {
                d.1.push_back((t, b));
            }
            let (a, b) = &mut *d;
            for s in [a, b] {
                while s.front().is_some_and(|p| t - p.0 > LIVE_SPAN * 1.1) {
                    s.pop_front();
                }
            }
        }
        self.value.set_text(label);
        self.area.queue_draw();
    }

    /// Show whole series over the last `span` seconds.
    pub fn set(&self, span: f64, a: SeriesData, b: SeriesData, label: &str) {
        self.span.set(span);
        *self.data.borrow_mut() = (a, b);
        self.value.set_text(label);
        self.area.queue_draw();
    }

    pub fn clear(&self) {
        self.span.set(LIVE_SPAN);
        let mut d = self.data.borrow_mut();
        d.0.clear();
        d.1.clear();
        self.area.queue_draw();
    }
}

/// Periods offered besides live data: (seconds, label).
fn ranges() -> [(f64, String); 3] {
    [
        (300.0, gettext("5 min")),
        (900.0, gettext("15 min")),
        (history::KEEP, gettext("1 hour")),
    ]
}

fn series(points: &[Point], f: impl Fn(&Point) -> f64) -> SeriesData {
    points.iter().map(|p| (p.t, f(p))).collect()
}

/// Averages over a period, for the chart labels.
fn mean(points: &[Point], f: impl Fn(&Point) -> f64) -> f64 {
    if points.is_empty() {
        0.0
    } else {
        points.iter().map(f).sum::<f64>() / points.len() as f64
    }
}

/// Fill four charts (CPU, memory, network, disk) from history points.
fn show_history(charts: [&Chart; 4], points: &[Point], span: f64) {
    let start = history::now() - span;
    let shown: Vec<Point> = points.iter().copied().filter(|p| p.t >= start).collect();
    let peak_cpu = shown.iter().map(|p| p.cpu).fold(0.0, f64::max);
    let peak_mem = shown.iter().map(|p| p.mem).fold(0.0, f64::max);
    charts[0].set(
        span,
        series(&shown, |p| p.cpu),
        Default::default(),
        &gettext("avg {avg} · peak {peak}")
            .replace("{avg}", &format::percent(mean(&shown, |p| p.cpu)))
            .replace("{peak}", &format::percent(peak_cpu)),
    );
    charts[1].set(
        span,
        series(&shown, |p| p.mem),
        Default::default(),
        &gettext("avg {avg} · peak {peak}")
            .replace("{avg}", &format::bytes_bin(mean(&shown, |p| p.mem) as u64))
            .replace("{peak}", &format::bytes_bin(peak_mem as u64)),
    );
    let rate = |v: f64| format!("{}/s", format::bytes(v as i64));
    charts[2].set(
        span,
        series(&shown, |p| p.net_rx),
        series(&shown, |p| p.net_tx),
        &format!(
            "↓ {}  ↑ {}",
            rate(mean(&shown, |p| p.net_rx)),
            rate(mean(&shown, |p| p.net_tx))
        ),
    );
    charts[3].set(
        span,
        series(&shown, |p| p.disk_read),
        series(&shown, |p| p.disk_write),
        &format!(
            "R {}  W {}",
            rate(mean(&shown, |p| p.disk_read)),
            rate(mean(&shown, |p| p.disk_write))
        ),
    );
}

/// "Live" plus [`ranges`]; `on_change` gets 0 for live, else seconds.
fn range_switcher(live: bool, on_change: impl Fn(f64) + 'static) -> adw::ToggleGroup {
    let group = adw::ToggleGroup::new();
    group.add_css_class("round");
    if live {
        group.add(
            adw::Toggle::builder()
                .name("0")
                .label(gettext("Live"))
                .build(),
        );
    }
    for (secs, label) in ranges() {
        group.add(
            adw::Toggle::builder()
                .name(secs.to_string())
                .label(label)
                .build(),
        );
    }
    group.set_halign(gtk::Align::Start);
    group.connect_active_name_notify(move |g| {
        let secs = g
            .active_name()
            .and_then(|n| n.parse::<f64>().ok())
            .unwrap_or(0.0);
        on_change(secs);
    });
    group
}

pub struct StatsView {
    pub widget: gtk::ScrolledWindow,
    ctx: Rc<Ctx>,
    id: String,
    /// 0: live; else the seconds of history shown.
    range: Cell<f64>,
    cpu: Rc<Chart>,
    mem: Rc<Chart>,
    net: Rc<Chart>,
    disk: Rc<Chart>,
    info: gtk::Label,
    task: RefCell<Option<glib::JoinHandle<()>>>,
}

impl StatsView {
    pub fn new(ctx: &Rc<Ctx>, id: &str) -> Rc<Self> {
        let cpu = Chart::new(&gettext("CPU usage"), false, ("", ""), None);
        let mem = Chart::new(&gettext("Memory usage"), false, ("", ""), None);
        let net = Chart::new(
            &gettext("Network I/O"),
            true,
            (&gettext("Received"), &gettext("Sent")),
            None,
        );
        let disk = Chart::new(
            &gettext("Disk I/O"),
            true,
            (&gettext("Read"), &gettext("Write")),
            None,
        );
        let grid = gtk::Grid::builder()
            .row_spacing(12)
            .column_spacing(12)
            .column_homogeneous(true)
            .build();
        grid.attach(&cpu.widget, 0, 0, 1, 1);
        grid.attach(&mem.widget, 1, 0, 1, 1);
        grid.attach(&net.widget, 0, 1, 1, 1);
        grid.attach(&disk.widget, 1, 1, 1, 1);
        let info = widgets::dim_label(&gettext("Waiting for data…"));
        info.set_xalign(0.0);
        info.set_hexpand(true);
        info.set_wrap(true);
        let top = widgets::hbox(12);
        let body = widgets::vbox(12);
        body.set_margin_top(6);
        body.append(&top);
        body.append(&grid);
        let widget = widgets::page_body(&body);
        let this = Rc::new(Self {
            widget,
            ctx: ctx.clone(),
            id: id.to_string(),
            range: Cell::new(0.0),
            cpu,
            mem,
            net,
            disk,
            info,
            task: RefCell::new(None),
        });
        let w = Rc::downgrade(&this);
        let switcher = range_switcher(true, move |secs| {
            if let Some(w) = w.upgrade() {
                w.range.set(secs);
                w.stop();
                w.start();
            }
        });
        top.append(&this.info);
        top.append(&switcher);
        let w = Rc::downgrade(&this);
        ctx.history.connect_updated(move || {
            let Some(w) = w.upgrade() else { return false };
            if w.range.get() > 0.0 && w.widget.is_mapped() {
                w.show_range();
            }
            true
        });
        this
    }

    fn show_range(&self) {
        let points = self.ctx.history.container(&self.id);
        show_history(
            [&self.cpu, &self.mem, &self.net, &self.disk],
            &points,
            self.range.get(),
        );
        self.info.set_text(&if points.is_empty() {
            gettext("No history yet: samples are taken every few seconds while Baleine is open.")
        } else {
            gettext("Averages over the period")
        });
    }

    pub fn start(self: &Rc<Self>) {
        if self.range.get() > 0.0 {
            self.show_range();
            return;
        }
        if self.task.borrow().is_some() {
            return;
        }
        for c in [&self.cpu, &self.mem, &self.net, &self.disk] {
            c.clear();
        }
        let rx = api::stream_stats(self.id.clone());
        let w = Rc::downgrade(self);
        let handle = glib::spawn_future_local(async move {
            let mut prev: Option<(Stats, std::time::Instant)> = None;
            while let Ok(item) = rx.recv().await {
                let Some(w) = w.upgrade() else { return };
                match item {
                    Ok(s) => {
                        let now = std::time::Instant::now();
                        w.cpu
                            .push(s.cpu_percent, None, &format::percent(s.cpu_percent));
                        let mem_label = if s.mem_limit > 0 {
                            format!(
                                "{} / {}",
                                format::bytes_bin(s.mem_usage),
                                format::bytes_bin(s.mem_limit)
                            )
                        } else {
                            format::bytes_bin(s.mem_usage)
                        };
                        w.mem.push(s.mem_usage as f64, None, &mem_label);
                        if let Some((p, t)) = prev {
                            let dt = now.duration_since(t).as_secs_f64().max(0.1);
                            let rx_rate = s.net_rx.saturating_sub(p.net_rx) as f64 / dt;
                            let tx_rate = s.net_tx.saturating_sub(p.net_tx) as f64 / dt;
                            let r_rate = s.blk_read.saturating_sub(p.blk_read) as f64 / dt;
                            let wr_rate = s.blk_write.saturating_sub(p.blk_write) as f64 / dt;
                            w.net.push(
                                rx_rate,
                                Some(tx_rate),
                                &format!(
                                    "↓ {}/s  ↑ {}/s",
                                    format::bytes(rx_rate as i64),
                                    format::bytes(tx_rate as i64)
                                ),
                            );
                            w.disk.push(
                                r_rate,
                                Some(wr_rate),
                                &format!(
                                    "R {}/s  W {}/s",
                                    format::bytes(r_rate as i64),
                                    format::bytes(wr_rate as i64)
                                ),
                            );
                        }
                        w.info.set_text(
                            &gettext("{pids} processes · {rx} received · {tx} sent · {r} read · {wr} written")
                                .replace("{pids}", &s.pids.to_string())
                                .replace("{rx}", &format::bytes(s.net_rx as i64))
                                .replace("{tx}", &format::bytes(s.net_tx as i64))
                                .replace("{r}", &format::bytes(s.blk_read as i64))
                                .replace("{wr}", &format::bytes(s.blk_write as i64)),
                        );
                        prev = Some((s, now));
                    }
                    Err(e) => {
                        w.info.set_text(&e);
                        break;
                    }
                }
            }
            if let Some(w) = w.upgrade() {
                w.task.borrow_mut().take();
            }
        });
        *self.task.borrow_mut() = Some(handle);
    }

    pub fn stop(&self) {
        if let Some(t) = self.task.borrow_mut().take() {
            t.abort();
        }
    }
}

impl Drop for StatsView {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Resource usage of all the containers: totals over time, and the
/// containers using the most.
pub fn open_overview(ctx: &Rc<Ctx>) {
    let cpu = Chart::new(&gettext("CPU usage"), false, ("", ""), None);
    let mem = Chart::new(&gettext("Memory usage"), false, ("", ""), None);
    let net = Chart::new(
        &gettext("Network I/O"),
        true,
        (&gettext("Received"), &gettext("Sent")),
        None,
    );
    let disk = Chart::new(
        &gettext("Disk I/O"),
        true,
        (&gettext("Read"), &gettext("Write")),
        None,
    );
    let grid = gtk::Grid::builder()
        .row_spacing(12)
        .column_spacing(12)
        .column_homogeneous(true)
        .build();
    grid.attach(&cpu.widget, 0, 0, 1, 1);
    grid.attach(&mem.widget, 1, 0, 1, 1);
    grid.attach(&net.widget, 0, 1, 1, 1);
    grid.attach(&disk.widget, 1, 1, 1, 1);
    let top = widgets::boxed_list();
    let top_group = adw::PreferencesGroup::builder()
        .title(gettext("Containers"))
        .description(gettext("Last sample, by CPU usage"))
        .build();
    top_group.add(&top);
    let range = Rc::new(Cell::new(300.0));
    let body = widgets::vbox(18);
    body.set_margin_top(6);
    let charts = Rc::new((cpu, mem, net, disk));
    let refresh = {
        let ctx = ctx.clone();
        let charts = charts.clone();
        let range = range.clone();
        let top = top.clone();
        let ncpu = ctx.engine.borrow().as_ref().map_or(1, |e| e.ncpu.max(1));
        Rc::new(move || {
            let (cpu, mem, net, disk) = &*charts;
            show_history([cpu, mem, net, disk], &ctx.history.totals(), range.get());
            widgets::clear_list(&top);
            let mut latest = ctx.history.latest();
            latest.sort_by(|a, b| b.2.cpu.total_cmp(&a.2.cpu));
            if latest.is_empty() {
                top.append(&widgets::placeholder_row(&gettext("No running containers")));
            }
            for (id, name, p) in latest.into_iter().take(15) {
                let row = widgets::plain_row(
                    &name,
                    &format!(
                        "{}  ·  ↓ {}/s  ↑ {}/s  ·  R {}/s  W {}/s",
                        format::bytes_bin(p.mem as u64),
                        format::bytes(p.net_rx as i64),
                        format::bytes(p.net_tx as i64),
                        format::bytes(p.disk_read as i64),
                        format::bytes(p.disk_write as i64),
                    ),
                );
                let bar = gtk::LevelBar::builder()
                    .min_value(0.0)
                    .max_value((ncpu * 100) as f64)
                    .value(p.cpu.min((ncpu * 100) as f64))
                    .width_request(80)
                    .valign(gtk::Align::Center)
                    .build();
                bar.update_property(&[gtk::accessible::Property::Label(&gettext("CPU usage"))]);
                row.add_suffix(&bar);
                let value = gtk::Label::new(Some(&format::percent(p.cpu)));
                value.add_css_class("numeric");
                value.set_width_chars(7);
                value.set_xalign(1.0);
                row.add_suffix(&value);
                let ctx2 = ctx.clone();
                row.set_activatable(true);
                row.connect_activated(move |r| {
                    if let Some(d) = r
                        .ancestor(adw::Dialog::static_type())
                        .and_downcast::<adw::Dialog>()
                    {
                        d.close();
                    }
                    let ctx3 = ctx2.clone();
                    let id = id.clone();
                    ctx2.spawn(
                        gettext("Cannot list containers"),
                        api::list_containers(),
                        move |list| {
                            if let Some(c) = list.iter().find(|c| c.id == id) {
                                super::container_details::open(&ctx3, c, Some("stats"));
                            }
                        },
                    );
                });
                top.append(&row);
            }
        })
    };
    let r = refresh.clone();
    let rr = range.clone();
    let switcher = range_switcher(false, move |secs| {
        rr.set(secs);
        r();
    });
    switcher.set_active_name(Some("300"));
    body.append(&switcher);
    body.append(&grid);
    body.append(&top_group);
    refresh();
    let alive = Rc::new(Cell::new(true));
    let a = alive.clone();
    let r = refresh.clone();
    ctx.history.connect_updated(move || {
        if a.get() {
            r();
        }
        a.get()
    });
    let header = adw::HeaderBar::new();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&widgets::page_body(&body)));
    let dialog = adw::Dialog::builder()
        .title(gettext("Resource Usage"))
        .content_width(900)
        .content_height(760)
        .child(&toolbar)
        .build();
    dialog.connect_closed(move |_| alive.set(false));
    dialog.present(Some(&ctx.window));
}
