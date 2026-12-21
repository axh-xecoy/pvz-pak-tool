// 小文件写入线程扩展性测试
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let nfiles: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(7835);
    let fsize: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20000);
    let base = args.get(3).cloned().unwrap_or_else(|| r"E:\pkt_bench\_scale".to_string());
    let buf = vec![0xABu8; fsize];

    for &threads in &[1usize, 2, 4, 8, 16] {
        // 模式A: 全部写同一个目录
        let dir = PathBuf::from(format!(r"{}\same_{}", base, threads));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let t = Instant::now();
        run(nfiles, &buf, threads, &dir, false);
        let same = t.elapsed();

        // 模式B: 每个线程写自己的子目录
        let dir = PathBuf::from(format!(r"{}\split_{}", base, threads));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let t = Instant::now();
        run(nfiles, &buf, threads, &dir, true);
        let split = t.elapsed();

        println!("threads={:2}  same-dir: {:>8.3}s ({:.3} ms/file)   split-dirs: {:>8.3}s ({:.3} ms/file)",
            threads, same.as_secs_f64(), same.as_secs_f64()*1000.0/nfiles as f64,
            split.as_secs_f64(), split.as_secs_f64()*1000.0/nfiles as f64);
        let _ = fs::remove_dir_all(&dir);
    }
    let _ = fs::remove_dir_all(&base);
}

fn run(nfiles: usize, buf: &[u8], threads: usize, dir: &std::path::Path, split: bool) {
    let next = Arc::new(AtomicUsize::new(0));
    let dir = Arc::new(dir.to_path_buf());
    let buf = Arc::new(buf.to_vec());
    let mut handles = Vec::new();
    for tid in 0..threads {
        let next = Arc::clone(&next);
        let dir = Arc::clone(&dir);
        let buf = Arc::clone(&buf);
        handles.push(thread::spawn(move || -> std::io::Result<()> {
            let subdir = if split { dir.join(format!("t{}", tid)) } else { dir.as_path().to_path_buf() };
            if split { fs::create_dir_all(&subdir)?; }
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= nfiles { break; }
                let mut f = fs::File::create(subdir.join(format!("f{}.bin", i)))?;
                f.write_all(&buf)?;
                // drop(f) == close
            }
            Ok(())
        }));
    }
    for h in handles { h.join().unwrap().unwrap(); }
}