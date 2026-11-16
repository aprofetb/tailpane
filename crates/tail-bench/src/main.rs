//! Workload generator and engine benchmarks for the success criteria.
//!
//! tail-bench gen <file> <size-mb>              synthetic log file
//! tail-bench write <dir> <files> <lines/s> <seconds>   append to N files at a combined rate
//! tail-bench index <file>                       time to tail preview and full index, index memory
//! tail-bench search <file> <pattern>            time for a regex scan of the whole file

use std::io::Write;
use std::time::{Duration, Instant};

use tail_core::{Engine, MatchOptions, Matcher, SourceOptions};

const LEVELS: [&str; 5] = ["INFO", "DEBUG", "WARN", "ERROR", "TRACE"];

fn line(i: u64) -> String {
    let lvl = LEVELS[(i * 7 % 23 % 5) as usize];
    format!(
        "2026-11-15 10:{:02}:{:02}.{:03} [{lvl:5}] worker-{:02} com.example.service.Handler - request id={i:010} took {}ms status={}\n",
        (i / 60_000) % 60,
        (i / 1000) % 60,
        i % 1000,
        i % 16,
        i * 13 % 997,
        if i % 41 == 0 { 500 } else { 200 }
    )
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("gen") => {
            let path = &args[1];
            let mb: u64 = args[2].parse()?;
            let target = mb << 20;
            let mut f = std::io::BufWriter::with_capacity(4 << 20, std::fs::File::create(path)?);
            let (mut written, mut i) = (0u64, 0u64);
            while written < target {
                let l = line(i);
                f.write_all(l.as_bytes())?;
                written += l.len() as u64;
                i += 1;
            }
            f.flush()?;
            println!("wrote {i} lines, {} MB to {path}", written >> 20);
        }
        Some("write") => {
            let dir = std::path::PathBuf::from(&args[1]);
            let files: usize = args[2].parse()?;
            let rate: u64 = args[3].parse()?;
            let secs: u64 = args[4].parse()?;
            std::fs::create_dir_all(&dir)?;
            let mut fs: Vec<std::fs::File> = (0..files)
                .map(|k| std::fs::OpenOptions::new().create(true).append(true).open(dir.join(format!("live-{k:02}.log"))))
                .collect::<Result<_, _>>()?;
            let start = Instant::now();
            let tick = Duration::from_millis(50);
            let per_tick = (rate as f64 * tick.as_secs_f64()).max(1.0) as u64;
            let mut i = 0u64;
            while start.elapsed() < Duration::from_secs(secs) {
                for _ in 0..per_tick {
                    let k = (i as usize) % files;
                    fs[k].write_all(line(i).as_bytes())?;
                    i += 1;
                }
                std::thread::sleep(tick);
            }
            println!("appended {i} lines to {files} files in {:.1}s ({:.0} lines/s)", start.elapsed().as_secs_f64(), i as f64 / start.elapsed().as_secs_f64());
        }
        Some("index") => {
            let path = &args[1];
            let eng = Engine::new();
            let t = Instant::now();
            let s = eng.open_file(path, SourceOptions::default());
            // Time until something can be drawn (tail preview while indexing).
            let mut preview_ms = None;
            loop {
                let snap = s.snapshot();
                if preview_ms.is_none() && !s.tail_preview(60).is_empty() {
                    preview_ms = Some(t.elapsed().as_secs_f64() * 1000.0);
                }
                if snap.indexing.is_none() && snap.line_count > 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let full = t.elapsed();
            let snap = s.snapshot();
            let t2 = Instant::now();
            let tail = s.read_lines(snap.line_count.saturating_sub(60), 60);
            let read_ms = t2.elapsed().as_secs_f64() * 1000.0;
            println!(
                "lines={} bytes={}MB preview={:.1}ms full_index={:.0}ms ({:.0} MB/s) read_last_60={:.2}ms index_heap={}KB last_line={:?}",
                snap.line_count,
                snap.bytes >> 20,
                preview_ms.unwrap_or(f64::NAN),
                full.as_secs_f64() * 1000.0,
                (snap.bytes as f64 / 1048576.0) / full.as_secs_f64(),
                read_ms,
                s.index_heap_bytes() / 1024,
                tail.last().map(|l| &l[..l.len().min(40)])
            );
        }
        Some("search") => {
            let path = &args[1];
            let pat = &args[2];
            let eng = Engine::new();
            let s = eng.open_file(path, SourceOptions::default());
            while s.snapshot().indexing.is_some() || s.snapshot().line_count == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            let m = Matcher::new(pat, MatchOptions { regex: true, ..Default::default() })?;
            let t = Instant::now();
            let mut hits = 0u64;
            let enc = s.encoding();
            s.scan_raw(0, u64::MAX, 1 << 20, |_, raw| {
                if m.is_match_raw(enc, raw) {
                    hits += 1;
                }
                true
            });
            let e = t.elapsed();
            println!("pattern={pat:?} hits={hits} time={:.0}ms ({:.0} MB/s)", e.as_secs_f64() * 1000.0, (s.snapshot().bytes as f64 / 1048576.0) / e.as_secs_f64());
        }
        _ => {
            eprintln!("usage: tail-bench gen|write|index|search ...");
            std::process::exit(2);
        }
    }
    Ok(())
}
