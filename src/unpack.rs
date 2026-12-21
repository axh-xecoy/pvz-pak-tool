use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use crate::pak::{parse_pak_info, show_pak_info_simple};
use crate::utils::{is_directory_empty, crypt_data};

/// 解包PAK文件到指定目录
pub fn unpack_pak(input_path: &Path, output_dir: &Path) -> io::Result<()> {
    // 验证输入文件
    if !input_path.exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("输入文件不存在: {}", input_path.display())
        ));
    }
    
    if !input_path.extension().map_or(false, |ext| ext == "pak") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "输入文件必须是 .pak 文件"
        ));
    }
    
    // 验证输出目录
    if output_dir.exists() && !is_directory_empty(output_dir)? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("输出目录不为空: {}", output_dir.display())
        ));
    }
    
    // 创建输出目录
    fs::create_dir_all(output_dir)?;
    
    println!("正在解包: {}", input_path.display());
    println!("输出目录: {}", output_dir.display());
    
    // 读取PAK文件
    let mut data = fs::read(input_path)?;
    
    // 检测是否加密
    let encrypted = detect_encryption(&data);
    
    if encrypted {
        crypt_data(&mut data);
    }
    
    // 解析PAK信息
    let (pak_info, header_size) = parse_pak_info(&data)?;
    
    println!("PAK 文件信息:");
    show_pak_info_simple(&data, encrypted, &pak_info.file_info_library);
    println!();
    
    let total_files = pak_info.file_info_library.len();
    let jobs = normalize_jobs();
    
    precreate_directories(output_dir, &pak_info.file_info_library)?;
    
    let data = Arc::new(data);
    let mut tasks = build_tasks(output_dir, &pak_info.file_info_library, header_size, data.len())?;
    tasks.sort_by(|a, b| b.size.cmp(&a.size));
    let tasks = Arc::new(tasks);
    if tasks.is_empty() {
        println!("正在解包: 100%");
        println!("解包完成！提取了 {} 个文件", pak_info.file_info_library.len());
        return Ok(());
    }
    
    let completed = Arc::new(AtomicUsize::new(0));
    let errored = Arc::new(AtomicBool::new(false));
    
    let completed_for_progress = Arc::clone(&completed);
    let errored_for_progress = Arc::clone(&errored);
    let progress_handle = thread::spawn(move || {
        let mut last_percent = usize::MAX;
        loop {
            if errored_for_progress.load(Ordering::Relaxed) {
                break;
            }
            
            let done = completed_for_progress.load(Ordering::Relaxed);
            let percent = if total_files == 0 { 100 } else { (done.saturating_mul(100)) / total_files };
            
            if percent != last_percent {
                print!("\r正在解包: {}%", percent);
                let _ = io::stdout().flush();
                last_percent = percent;
                if percent >= 100 {
                    break;
                }
            }
            
            thread::sleep(Duration::from_millis(50));
        }
        println!();
    });
    
    let effective_jobs = jobs.min(tasks.len()).max(1);
    let next_index = Arc::new(AtomicUsize::new(0));
    
    let mut handles = Vec::with_capacity(effective_jobs);
    for _ in 0..effective_jobs {
        let data = Arc::clone(&data);
        let tasks = Arc::clone(&tasks);
        let completed = Arc::clone(&completed);
        let errored = Arc::clone(&errored);
        let next_index = Arc::clone(&next_index);
        
        let handle = thread::spawn(move || -> io::Result<()> {
            loop {
                if errored.load(Ordering::Relaxed) {
                    break;
                }
                
                let idx = next_index.fetch_add(1, Ordering::Relaxed);
                if idx >= tasks.len() {
                    break;
                }
                
                let task = &tasks[idx];
                let output_file = File::create(&task.path)?;
                let mut writer = BufWriter::with_capacity(1024 * 1024, output_file);
                writer.write_all(&data[task.offset..task.offset + task.size])?;
                completed.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        });
        handles.push(handle);
    }
    
    let mut first_error: Option<io::Error> = None;
    for handle in handles {
        match handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                errored.store(true, Ordering::Relaxed);
                if first_error.is_none() {
                    first_error = Some(e);
                }
            }
            Err(_) => {
                errored.store(true, Ordering::Relaxed);
                if first_error.is_none() {
                    first_error = Some(io::Error::new(io::ErrorKind::Other, "解包线程崩溃"));
                }
            }
        }
    }
    
    if first_error.is_some() {
        errored.store(true, Ordering::Relaxed);
    } else {
        completed.store(total_files, Ordering::Relaxed);
    }
    
    let _ = progress_handle.join();
    
    if let Some(e) = first_error {
        return Err(e);
    }
    
    println!("解包完成！提取了 {} 个文件", pak_info.file_info_library.len());
    Ok(())
}

#[derive(Clone)]
struct Task {
    path: PathBuf,
    offset: usize,
    size: usize,
}

fn normalize_jobs() -> usize {
    thread::available_parallelism().map(|n| n.get()).unwrap_or(1).max(1)
}

fn precreate_directories(output_dir: &Path, files: &[crate::pak::FileInfo]) -> io::Result<()> {
    let mut dirs: HashSet<PathBuf> = HashSet::new();
    dirs.insert(output_dir.to_path_buf());
    
    for file_info in files {
        let path = output_dir.join(&file_info.file_name);
        if let Some(parent) = path.parent() {
            dirs.insert(parent.to_path_buf());
        }
    }
    
    for dir in dirs {
        fs::create_dir_all(dir)?;
    }
    
    Ok(())
}

fn build_tasks(
    output_dir: &Path,
    files: &[crate::pak::FileInfo],
    header_size: usize,
    data_len: usize
) -> io::Result<Vec<Task>> {
    let mut tasks = Vec::with_capacity(files.len());
    let mut offset = header_size;
    
    for file_info in files {
        let size = file_info.z_size as usize;
        if offset + size > data_len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("文件 {} 数据超出PAK文件边界", file_info.file_name)
            ));
        }
        tasks.push(Task {
            path: output_dir.join(&file_info.file_name),
            offset,
            size,
        });
        offset += size;
    }
    
    Ok(tasks)
}

/// 检测PAK文件是否加密
fn detect_encryption(data: &[u8]) -> bool {
    if data.len() < 8 {
        return false;
    }
    
    // 检查magic number
    let magic = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    
    // PC版加密后的magic是0x4D37BD37 (1295498551)
    // 解密后应该是0xBAC04AC0
    magic == 0x4D37BD37
} 
