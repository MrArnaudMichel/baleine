//! Live resource charts for a container, drawn with Cairo.

use super::widgets;
use crate::api::{self, Stats};
use crate::format;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

const POINTS: usize = 90;

/// A small area chart with up to two series.
pub struct Chart {
    pub widget: gtk::Box,
    area: gtk::DrawingArea,
    value: gtk::Label,
    data: Rc<RefCell<(VecDeque<f64>, VecDeque<f64>)>>,
    fixed_max: Option<f64>,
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

        let data: Rc<RefCell<(VecDeque<f64>, VecDeque<f64>)>> = Default::default();
        let d = data.clone();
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
            let max = fixed_max.unwrap_or_else(|| {
                data.0
                    .iter()
                    .chain(data.1.iter())
                    .cloned()
                    .fold(0.0f64, f64::max)
                    .max(1e-9)
                    * 1.15
            });
            let draw = |series: &VecDeque<f64>, c: &gtk::gdk::RGBA| {
                if series.len() < 2 {
                    return;
                }
                let step = w / (POINTS - 1) as f64;
                let x0 = w - step * (series.len() - 1) as f64;
                let y = |v: f64| h - 2.0 - (v / max).clamp(0.0, 1.0) * (h - 6.0);
                cr.move_to(x0, h);
                for (i, v) in series.iter().enumerate() {
                    cr.line_to(x0 + step * i as f64, y(*v));
                }
                cr.line_to(w, h);
                cr.close_path();
                cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 0.18);
                let _ = cr.fill();
                for (i, v) in series.iter().enumerate() {
                    let x = x0 + step * i as f64;
                    if i == 0 {
                        cr.move_to(x, y(*v));
                    } else {
                        cr.line_to(x, y(*v));
                    }
                }
                cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 1.0);
                cr.set_line_width(2.0);
                let _ = cr.stroke();
            };
            draw(&data.0, &accent);
            draw(&data.1, &warn);
        });
        Rc::new(Self {
            widget,
            area,
            value,
            data,
            fixed_max,
        })
    }

    pub fn push(&self, a: f64, b: Option<f64>, label: &str) {
        {
            let mut d = self.data.borrow_mut();
            d.0.push_back(a);
            if d.0.len() > POINTS {
                d.0.pop_front();
            }
            if let Some(b) = b {
                d.1.push_back(b);
                if d.1.len() > POINTS {
                    d.1.pop_front();
                }
            }
        }
        let _ = self.fixed_max;
        self.value.set_text(label);
        self.area.queue_draw();
    }

    pub fn clear(&self) {
        let mut d = self.data.borrow_mut();
        d.0.clear();
        d.1.clear();
        self.area.queue_draw();
    }
}

pub struct StatsView {
    pub widget: gtk::ScrolledWindow,
    id: String,
    cpu: Rc<Chart>,
    mem: Rc<Chart>,
    net: Rc<Chart>,
    disk: Rc<Chart>,
    info: gtk::Label,
    task: RefCell<Option<glib::JoinHandle<()>>>,
}

impl StatsView {
    pub fn new(id: &str) -> Rc<Self> {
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
        let body = widgets::vbox(12);
        body.set_margin_top(6);
        body.append(&info);
        body.append(&grid);
        let widget = widgets::page_body(&body);
        Rc::new(Self {
            widget,
            id: id.to_string(),
            cpu,
            mem,
            net,
            disk,
            info,
            task: RefCell::new(None),
        })
    }

    pub fn start(self: &Rc<Self>) {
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
