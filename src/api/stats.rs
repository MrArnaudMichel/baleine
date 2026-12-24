//! Resource usage statistics.

use super::*;

#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub cpu_percent: f64,
    pub mem_usage: u64,
    pub mem_limit: u64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub blk_read: u64,
    pub blk_write: u64,
    pub pids: u64,
}

pub fn compute_stats(s: &ContainerStatsResponse) -> Stats {
    let mut out = Stats::default();
    if let (Some(cpu), Some(pre)) = (&s.cpu_stats, &s.precpu_stats) {
        let total = cpu
            .cpu_usage
            .as_ref()
            .and_then(|u| u.total_usage)
            .unwrap_or(0);
        let pre_total = pre
            .cpu_usage
            .as_ref()
            .and_then(|u| u.total_usage)
            .unwrap_or(0);
        let sys = cpu.system_cpu_usage.unwrap_or(0);
        let pre_sys = pre.system_cpu_usage.unwrap_or(0);
        let ncpu = cpu
            .online_cpus
            .map(|n| n as f64)
            .or_else(|| {
                cpu.cpu_usage
                    .as_ref()
                    .and_then(|u| u.percpu_usage.as_ref())
                    .map(|p| p.len() as f64)
            })
            .unwrap_or(1.0)
            .max(1.0);
        let cpu_delta = total.saturating_sub(pre_total) as f64;
        let sys_delta = sys.saturating_sub(pre_sys) as f64;
        if sys_delta > 0.0 && cpu_delta > 0.0 {
            out.cpu_percent = cpu_delta / sys_delta * ncpu * 100.0;
        }
    }
    if let Some(m) = &s.memory_stats {
        let usage = m.usage.unwrap_or(0);
        let cache = m
            .stats
            .as_ref()
            .and_then(|st| {
                st.get("inactive_file")
                    .or_else(|| st.get("total_inactive_file"))
                    .or_else(|| st.get("cache"))
            })
            .copied()
            .unwrap_or(0);
        out.mem_usage = usage.saturating_sub(cache);
        out.mem_limit = m.limit.unwrap_or(0);
    }
    if let Some(nets) = &s.networks {
        for n in nets.values() {
            out.net_rx += n.rx_bytes.unwrap_or(0);
            out.net_tx += n.tx_bytes.unwrap_or(0);
        }
    }
    if let Some(entries) = s
        .blkio_stats
        .as_ref()
        .and_then(|b| b.io_service_bytes_recursive.as_ref())
    {
        for e in entries {
            match e.op.as_deref().map(str::to_lowercase).as_deref() {
                Some("read") => out.blk_read += e.value.unwrap_or(0),
                Some("write") => out.blk_write += e.value.unwrap_or(0),
                _ => {}
            }
        }
    }
    out.pids = s.pids_stats.as_ref().and_then(|p| p.current).unwrap_or(0);
    out
}

/// One stats sample per running container (concurrently).
pub async fn stats_snapshot(ids: Vec<String>) -> Result<HashMap<String, Stats>> {
    let d = docker()?;
    let futs = ids.into_iter().map(|id| {
        let d = d.clone();
        async move {
            let mut s = d.stats(
                &id,
                Some(qp::StatsOptions {
                    stream: false,
                    one_shot: false,
                }),
            );
            let r = tokio::time::timeout(std::time::Duration::from_secs(6), s.next()).await;
            match r {
                Ok(Some(Ok(st))) => Some((id, compute_stats(&st))),
                _ => None,
            }
        }
    });
    Ok(futures_util::future::join_all(futs)
        .await
        .into_iter()
        .flatten()
        .collect())
}

pub fn stream_stats(id: String) -> async_channel::Receiver<Result<Stats, String>> {
    crate::runtime::channel(8, move |tx| async move {
        let d = match docker() {
            Ok(d) => d,
            Err(e) => {
                let _ = tx.send(Err(e.to_string())).await;
                return;
            }
        };
        let mut s = d.stats(
            &id,
            Some(qp::StatsOptions {
                stream: true,
                one_shot: false,
            }),
        );
        while let Some(item) = s.next().await {
            let v = item.map(|st| compute_stats(&st)).map_err(|e| e.to_string());
            if tx.send(v).await.is_err() {
                return;
            }
        }
    })
}
