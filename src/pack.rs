use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::collections::HashSet;
use crate::pak::{FileInfo, PakInfo};

/// 收集目录中的所有文件（单趟遍历：同时取文件名、路径和大小）
///
/// 使用 `entry.file_type()` / `entry.metadata()`，避免对每个条目额外调用
/// `path.is_file()` / `fs::metadata()` 造成的重复 stat 系统调用。
pub fn collect_files(dir: &Path, base_dir: &Path) -> io::Result<Vec<(String, PathBuf, u64)>> {
    let mut files = Vec::new();
    collect_into(dir, base_dir, &mut files)?;
    Ok(files)
}

fn collect_into(dir: &Path, base_dir: &Path, files: &mut Vec<(String, PathBuf, u64)>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_file() {
            let path = entry.path();
            let relative_path = path.strip_prefix(base_dir)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            let relative_str = relative_path.to_string_lossy().replace('/', "\\"); // 使用Windows风格路径
            let size = entry.metadata()?.len();
            files.push((relative_str, path, size));
        } else if file_type.is_dir() {
            // 递归处理子目录
            collect_into(&entry.path(), base_dir, files)?;
        }
    }
    Ok(())
}

/// 将目录打包为PAK文件
pub fn pack_to_pak(input_dir: &Path, output_path: &Path) -> io::Result<()> {
    // 验证输入目录
    if !input_dir.exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("输入目录不存在: {}", input_dir.display())
        ));
    }
    
    if !input_dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "输入路径必须是目录"
        ));
    }
    
    // 验证输出文件
    if let Some(ext) = output_path.extension() {
        if ext != "pak" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "输出文件必须是 .pak 文件"
            ));
        }
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "输出文件必须是 .pak 文件"
        ));
    }
    
    // 检查输出文件是否已存在
    if output_path.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("输出文件已存在: {}", output_path.display())
        ));
    }
    
    println!("正在打包: {}", input_dir.display());
    println!("输出文件: {}", output_path.display());
    
    // 收集所有文件（文件名 + 路径 + 大小，一趟完成）
    let files = collect_files(input_dir, input_dir)?;
    
    if files.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "输入目录为空"
        ));
    }
    
    println!("找到 {} 个文件", files.len());
    
    // 检查文件名重复（借用字符串，避免克隆）
    let mut file_names: HashSet<&str> = HashSet::with_capacity(files.len());
    for (relative_path, _, _) in &files {
        if !file_names.insert(relative_path.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("发现重复的文件名: {}", relative_path)
            ));
        }
    }
    
    // 构建文件信息
    let mut file_infos = Vec::with_capacity(files.len());
    for (relative_path, _, file_size) in &files {
        if *file_size > u32::MAX as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("文件过大 (>4GB): {}", relative_path)
            ));
        }
        
        file_infos.push(FileInfo {
            file_name: relative_path.clone(),
            z_size: *file_size as u32,
            _size: *file_size as u32,
            _file_time: PakInfo::DEFAULT_FILE_TIME,
        });
    }
    
    // 创建PAK文件
    let mut pak_info = PakInfo::new();
    pak_info.file_info_library = file_infos;
    pak_info.compress = Some(false); // 不压缩模式
    
    let output_file = File::create(output_path)?;
    let mut writer = BufWriter::with_capacity(1024 * 1024, output_file);
    
    // 写入头部（边写边加密：XOR 与位置无关，无需写完后整文件二次遍历）
    writer.write_all(&xor_bytes(&PakInfo::MAGIC.to_le_bytes()))?;
    writer.write_all(&xor_bytes(&PakInfo::VERSION.to_le_bytes()))?;
    
    // 写入文件信息
    for file_info in &pak_info.file_info_library {
        writer.write_all(&[xor_byte(0)])?; // flag
        write_string_by_u8_head_enc(&mut writer, &file_info.file_name)?;
        writer.write_all(&xor_bytes(&file_info.z_size.to_le_bytes()))?;
        
        // 如果启用压缩，写入原始大小
        if pak_info.compress.unwrap_or(false) {
            writer.write_all(&xor_bytes(&file_info._size.to_le_bytes()))?;
        }
        
        // 总是写入文件时间戳
        writer.write_all(&xor_bytes(&file_info._file_time.to_le_bytes()))?;
    }
    
    // 写入结束标志
    writer.write_all(&[xor_byte(PakInfo::INFO_END)])?;
    
    // 写入文件数据（流式复制 + 边读边加密，避免整文件载入内存和二次读写）
    let total_files = files.len();
    let mut last_percent = usize::MAX;
    let mut buf = vec![0u8; 1024 * 1024];
    for (index, (_, file_path, _)) in files.iter().enumerate() {
        let mut src = File::open(file_path)?;
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            xor_slice(&mut buf[..n]);
            writer.write_all(&buf[..n])?;
        }
        
        let done = index + 1;
        let percent = (done.saturating_mul(100)) / total_files;
        if percent != last_percent {
            print!("\r正在打包: {}%", percent);
            let _ = io::stdout().flush();
            last_percent = percent;
        }
    }
    println!();
    
    // 刷新缓冲区
    writer.flush()?;
    drop(writer);
    
    println!("打包完成！生成了包含 {} 个文件的PAK", pak_info.file_info_library.len());
    
    // 显示文件大小
    let output_size = fs::metadata(output_path)?.len();
    println!("输出文件大小: {:.2} MB", output_size as f64 / 1024.0 / 1024.0);
    
    Ok(())
}

/// PC版PAK加密：整文件异或 0xF7
const CRYPT_KEY: u8 = 0xF7;

#[inline]
fn xor_byte(b: u8) -> u8 {
    b ^ CRYPT_KEY
}

fn xor_bytes(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().map(|b| b ^ CRYPT_KEY).collect()
}

fn xor_slice(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        *b ^= CRYPT_KEY;
    }
}

/// 写入 u8 长度前缀字符串（GBK编码，边编码边加密）
fn write_string_by_u8_head_enc(writer: &mut impl Write, s: &str) -> io::Result<()> {
    let (encoded, _, _) = encoding_rs::GBK.encode(s);
    let bytes = encoded.as_ref();
    
    if bytes.len() > 255 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("String too long: {} bytes (max 255)", bytes.len())
        ));
    }
    
    writer.write_all(&[xor_byte(bytes.len() as u8)])?;
    let mut enc_buf = bytes.to_vec();
    xor_slice(&mut enc_buf);
    writer.write_all(&enc_buf)?;
    Ok(())
}