//! Headless Studio frame benchmark: no compositor, no GPU, no window.
//!
//! Run with the same pages/theme on each machine and compare with the GPUI
//! figures from `mandara msg diagnostics frames` in the demo sandbox.
//!
//! ```text
//! STUDIO_BENCH_FRAMES=600 STUDIO_BENCH_PAGE=themes STUDIO_BENCH_THEME=dark \
//!   cargo run --release --bin bench
//! ```

use std::time::Instant;

use cpui::{Context, Offscreen};
use mandara_studio_cpui::{Page, StudioApp, theme_bridge};

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn page() -> Page {
    match std::env::var("STUDIO_BENCH_PAGE").as_deref() {
        Ok("bar") => Page::Bar,
        Ok("themes") => Page::Themes,
        Ok("plugins") => Page::Plugins,
        _ => Page::Home,
    }
}

fn rss_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        let value = line.strip_prefix("VmRSS:")?;
        value.split_whitespace().next()?.parse().ok()
    })
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[index]
}

fn main() -> Result<(), cpui::Error> {
    let frames = env_usize("STUDIO_BENCH_FRAMES", 600).max(4);
    let size = env_usize("STUDIO_BENCH_WIDTH", 1280) as f32;
    let height = env_usize("STUDIO_BENCH_HEIGHT", 800) as f32;
    let (light, dark) = theme_bridge::themes();
    let theme = if std::env::var("STUDIO_BENCH_THEME").as_deref() == Ok("dark") { dark } else { light };

    let mut target = Offscreen::new(size, height, 1.0)?;
    let mut ctx = Context::new(theme);
    let mut app = StudioApp { page: page(), ..Default::default() };

    let mut samples = Vec::with_capacity(frames);
    for tick in 0..frames {
        app.tick = tick as u32;
        let start = Instant::now();
        let output = ctx.frame(&mut target, &mut app);
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        std::hint::black_box(output.drawn);
        // First frames allocate the canvas and glyph caches; they are warm-up.
        if tick >= 2 {
            samples.push(elapsed);
        }
    }
    samples.sort_by(f64::total_cmp);

    let sum: f64 = samples.iter().sum();
    let mean = sum / samples.len() as f64;
    println!("{{\"pages\":\"{}\",\"frames\":{},\"size\":[{},{}],\"theme\":\"{}\",\"mean_ms\":{:.4},\"p50_ms\":{:.4},\"p95_ms\":{:.4},\"p99_ms\":{:.4},\"max_ms\":{:.4},\"rss_kib\":{}}}",
        std::env::var("STUDIO_BENCH_PAGE").unwrap_or_else(|_| "home".into()),
        samples.len(),
        size as u32,
        height as u32,
        std::env::var("STUDIO_BENCH_THEME").unwrap_or_else(|_| "light".into()),
        mean,
        percentile(&samples, 0.50),
        percentile(&samples, 0.95),
        percentile(&samples, 0.99),
        samples.last().copied().unwrap_or(0.0),
        rss_kib().unwrap_or(0),
    );
    Ok(())
}
