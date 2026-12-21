// 性能分析基准：拆分 unpack 各阶段耗时
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;
use pvz_pak_tool::pak::parse_pak_info;
use pvz_pak_tool::utils::crypt_data;

#[derive(Clone)]
struct Task {
    path: PathBuf,
    offset: usize,
    size: usize,
}

fn write_phase(output_dir: &Path, tasks: &[Task], data: &Arc<Vec<u8>>, threads: usize) {
    let pre = Instant::now();
    // precreate dirs
    let mut dirs: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    dirs.insert(output_dir.to_path_buf());
    for t in tasks {
        if let Some(parent) = t.path.parent() {
            dirs.insert(parent.to_path_buf());
        }
    }
    for dir in &dirs {
        let _ = fs::create_dir_all(dir);
    }
    println!("  precreate_dirs({} dirs): {:?}", dirs.len(), pre.elapsed());

    let next_index = Arc::new(AtomicUsize::new(0));
    let tasks = Arc::new(tasks.to_vec());
    let data2 = Arc::clone(data);
    let start = Instant::now();
    let mut handles = Vec::new();
    for _ in 0..threads {
        let next_index = Arc::clone(&next_index);
        let tasks = Arc::clone(&tasks);
        let data2 = Arc::clone(&data2);
        handles.push(thread::spawn(move || -> std::io::Result<()> {
            loop {
                let idx = next_index.fetch_add(1, Ordering::Relaxed);
                if idx >= tasks.len() {
                    break;
                }
                let task = &tasks[idx];
                let output_file = fs::File::create(&task.path)?;
                let mut writer = BufWriter::with_capacity(1024 * 1024, output_file);
                writer.write_all(&data2[task.offset..task.offset + task.size])?;
            }
            Ok(())
        }));
    }
    for h in handles {
        h.join().unwrap().unwrap();
    }
    println!("  write_phase({} threads): {:?}", threads, start.elapsed());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let pak = args.get(1).cloned().unwrap_or_else(|| "main.pak".to_string());
    let out = args.get(2).cloned().unwrap_or_else(|| r"E:\pkt_bench\out".to_string());

    // 阶段1: 整文件读取
    let t0 = Instant::now();
    let mut data = fs::read(&pak).unwrap();
    let d_read = t0.elapsed();
    println!("1. fs::read({} MB): {:?}", data.len() / 1024 / 1024, d_read);

    // 阶段2: 全文件 XOR 解密
    let t1 = Instant::now();
    crypt_data(&mut data);
    let d_xor = t1.elapsed();
    println!("2. crypt_data (XOR whole file): {:?}", d_xor);

    // 阶段3: 解析头部
    let t2 = Instant::now();
    let (info, header_size) = parse_pak_info(&data).unwrap();
    let d_parse = t2.elapsed();
    println!("3. parse_pak_info: {:?} ({} files, header {} B)", d_parse, info.file_info_library.len(), header_size);

    // 文件大小分布
    let mut sizes: Vec<usize> = info.file_info_library.iter().map(|f| f.z_size as usize).collect();
    sizes.sort_unstable();
    let total: usize = sizes.iter().sum();
    println!("   size dist: min={} med={} p90={} max={} total={:.1}MB",
        sizes[0], sizes[sizes.len()/2], sizes[sizes.len()*9/10], sizes[sizes.len()-1], total as f64/1048576.0);

    // 构建任务
    let mut tasks = Vec::with_capacity(info.file_info_library.len());
    let mut offset = header_size;
    for fi in &info.file_info_library {
        tasks.push(Task { path: Path::new(&out).join(&fi.file_name), offset, size: fi.z_size as usize });
        offset += fi.z_size as usize;
    }
    tasks.sort_by(|a, b| b.size.cmp(&a.size));

    let data = Arc::new(data);

    // 阶段4: 写盘（不同线程数）
    println!("4. write phase:");
    for &threads in &[1usize, 4, 8, 16] {
        let dir = format!(r"{}\_t{}", out, threads);
        let _ = fs::remove_dir_all(&dir);
        write_phase(Path::new(&dir), &tasks, &data, threads);
        let _ = fs::remove_dir_all(&dir);
    }

    // 参考: 单一大文件顺序写 164MB 的速度
    println!("5. reference: sequential write of same bytes as ONE file:");
    let big = Path::new(&out).join("_bigfile.bin");
    let _ = fs::remove_file(&big);
    let t3 = Instant::now();
    {
        let mut f = fs::File::create(&big).unwrap();
        let mut w = BufWriter::with_capacity(4 * 1024 * 1024, &mut f);
        // 复用 data 的前 total 字节
        for chunk in data.chunks(4 * 1024 * 1024) {
            w.write_all(chunk).unwrap();
        }
        w.flush().unwrap();
    }
    println!("   write {:.1} MB as one file: {:?}", total as f64/1048576.0, t3.elapsed());
    let _ = fs::remove_file(&big);
    let _ = fs::remove_dir_all(&out);
}